//! The loop: one `user.message` in, a turn of model calls and tool runs out.
//!
//! The shape is fixed by `spec/tech/sessions.md`: the model is asked, its reply is
//! committed, every tool call it asked for runs in order, and the model is asked
//! again with the results in the transcript. Nothing here branches on the model,
//! the provider, or the frontend, and nothing runs a loop of its own.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::{self, Write as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use servo_agent_sdk::BackgroundProcesses;
use servo_agent_sdk::Media;
use servo_agent_sdk::{
    ApprovalReport, BashCall, BashOutput, ContextEntry, ContextInfo, ContextPolicy, EndReason,
    Error, HookEvent, HookPayload, IdentityContextPolicy, NetworkPolicy, PromptAdornment, Provider,
    Reaped, RegisteredCommand, RegisteredHook, ReloadReport, Result, SandboxPosture, SlashCommand,
    StatusContribution,
};
use servo_agent_sdk::{
    BASH_TOOL_NAME, BashArgs, BlobRef, CallId, ContentPart, EventPayload, FinishReason, HookPoint,
    Message, ModelDelta, ModelReply, ModelRequest, MsgId, PluginRef, PromptReport, PromptSize,
    ReapOutcome, ReasoningEffort, ReasoningField, ReasoningInfo, ReqId, SessionId, SessionInfo,
    Sha256Hex, StoppedBy, ToolCall, ToolCallDelta, ToolDefinition, TurnId, TurnReason, Usage,
    WakeTrigger,
};
use tokio_util::sync::CancellationToken;

mod elicit;
mod escalation;
mod owner;
mod person_shell;

pub(crate) use escalation::Approvals;
pub(crate) use owner::OwnerRequests;

use crate::aside::{AsideSeed, Seed};
use crate::attachment::Attachment;
use crate::background::{Background, BackgroundReconciliation};
use crate::child::{ModelSelector, ReasoningSelector, SharedContext};
use crate::config::{CacheMode, PARTS_CAPABILITIES_HINT, Part, ReasoningProfile};
use crate::dispatch::{CallScope, Dispatcher};
use crate::events::{Emitter, SinkError};
use crate::fold::{fold, tool_result_text};
use crate::hash::sha256_hex;
use crate::hooks::{HookChain, Verdict};
use crate::plugins::{RedactionBoundary, RedactionPass};
use crate::prompt::{BASE_PROMPT_MAX_TOKENS, Prompt, estimate_tokens};
use crate::retry::{RetryPolicy, attempt_with_retry, error_kind};
use crate::shell::{CallClocks, Outcome, OutputTap, Shell, ShellCall, Stop};
use crate::steer::Steering;

/// The version of the `events.jsonl` shape this core writes.
pub const SCHEMA_VERSION: u32 = 1;

struct HandedBackground {
    service: Arc<Background>,
    reconciliation: BackgroundReconciliation,
}

/// Background reconciliation already done before a session was rebuilt. The CLI
/// settles process groups and background guards before it can read the log or
/// build the live shell, so it hands the reconciled service across that boundary
/// instead of reconciling the same guards a second time and losing the job ids
/// and unverified statuses the first pass found.
static HANDED_BACKGROUNDS: LazyLock<Mutex<HashMap<SessionId, HandedBackground>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// The service a resumed session adopted from the early pass. Weak because the
/// session's shell owns it; a handle that asks for the session's background uses
/// this instead of the fresh service its shell was built with before resume.
static ADOPTED_BACKGROUNDS: LazyLock<Mutex<HashMap<SessionId, Weak<Background>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) fn adopted_background(id: &SessionId) -> Option<Arc<Background>> {
    let mut adopted = ADOPTED_BACKGROUNDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match adopted.get(id).and_then(Weak::upgrade) {
        Some(background) => Some(background),
        None => {
            adopted.remove(id);
            None
        }
    }
}

fn forget_adopted_background(id: &SessionId) {
    ADOPTED_BACKGROUNDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(id);
}

/// Where a `model.response`'s parsed reply bytes are written before the event
/// that cites them is committed, so its blob reference in the log always resolves.
///
/// `Debug` keeps [`SessionSettings`] debuggable without hiding the store.
pub trait BlobStore: Send + Sync + fmt::Debug {
    fn write(&self, bytes: &[u8]) -> Result<BlobRef>;

    /// The bytes `blob` names, for an attachment a resumed session sends again.
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>>;
}

impl BlobStore for crate::OpenSession {
    fn write(&self, bytes: &[u8]) -> Result<BlobRef> {
        self.write_blob(bytes)
            .map_err(|error| Error::Other(error.to_string()))
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        self.read_blob(blob)
            .map_err(|error| Error::Other(error.to_string()))
    }
}

/// The three names a model is addressed by.
///
/// All three are recorded whenever the model changes, because a model id alone
/// does not say which endpoint served it or which encoder wrote its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelChoice {
    /// The configured endpoint name, e.g. `local`.
    pub provider: String,
    pub model: String,
    /// The encoder serving it, e.g. `chat_completions`.
    pub api: String,
}

/// The provider and model a remembered reasoning effort belongs to.
type ModelKey = (String, String);

/// A resolved model switch that has passed validation and is ready to commit.
struct PreparedModelSwitch {
    provider: Arc<dyn Provider>,
    choice: ModelChoice,
    reasoning: ReasoningProfile,
    redaction: Vec<String>,
    target: ModelKey,
    retained: Option<ReasoningEffort>,
    effort_changed: bool,
    withdrawn: bool,
}

/// A provider resolved for a model spec, with the model choice and its reasoning
/// capability.
pub(crate) type ResolvedProvider = (Arc<dyn Provider>, ModelChoice, ReasoningProfile);

/// A resolved provider together with the endpoint values the redaction
/// boundary must scrub.
pub(crate) type ResolvedProviderWithRedaction = (
    Arc<dyn Provider>,
    ModelChoice,
    ReasoningProfile,
    Vec<String>,
);

/// Where a session gets a provider it was not started with.
///
/// The session owns the model; the endpoint keys, base URLs and the build's
/// encoder table belong to whoever assembled it, so resolving a model string is
/// theirs and not the loop's.
pub trait Providers: Send + Sync + fmt::Debug {
    /// Resolve `spec` — `provider/model` or a bare id — and build what serves it,
    /// with the reasoning capability the resolved model declares.
    fn resolve(&self, spec: &str) -> Result<ResolvedProvider>;

    /// Endpoint URLs, header values, and resolved keys `spec` would use, so the
    /// host's redaction boundary can scrub them too.
    fn redaction_values(&self, _spec: &str) -> Vec<String> {
        Vec::new()
    }

    /// Resolve `spec` and return the values to seed redaction with.
    ///
    /// The default calls [`resolve`](Self::resolve) and then
    /// [`redaction_values`](Self::redaction_values). Implementations whose
    /// resolution reads a secret store should override this so a model switch
    /// resolves the key once.
    fn resolve_with_redaction(&self, spec: &str) -> Result<ResolvedProviderWithRedaction> {
        let (provider, choice, reasoning) = self.resolve(spec)?;
        let values = self.redaction_values(spec);
        Ok((provider, choice, reasoning, values))
    }

    /// The provider the summarizer role asks: `model.summarizer`, which is the
    /// default model when none is set.
    ///
    /// A host that has no roles has no summarizer, so the default refuses, and a
    /// session built on one is never titled.
    fn resolve_summarizer(&self) -> Result<ResolvedProvider> {
        Err(Error::Invalid(
            "this host has no summarizer role".to_owned(),
        ))
    }
}

/// Everything a refresh rebuilt, ready for the session to install.
///
/// The host owns config, plugins, and executor construction; the session owns
/// the decision to accept the whole bundle or none of it.
pub struct SessionRefresh {
    pub prompt: Prompt,
    pub provider: Arc<dyn Provider>,
    /// The reasoning capability the reloaded config declares for the model.
    pub reasoning: ReasoningProfile,
    pub shell: Shell,
    pub hooks: Vec<RegisteredHook>,
    pub hook_timeouts: BTreeMap<String, Duration>,
    pub plugins: Vec<PluginRef>,
    pub context_policy: Arc<dyn ContextPolicy>,
    pub providers: Option<Arc<dyn Providers>>,
    pub redaction: RedactionBoundary,
    /// The encoder serving the refreshed provider endpoint.
    pub api: String,
    /// The executor id the refreshed shell and commands were built for.
    pub executor: String,
    /// The commands for an existing dispatcher to install.
    pub commands: Vec<RegisteredCommand>,
    /// A dispatcher to adopt when the session had none and now hosts commands.
    pub dispatcher: Option<Arc<Dispatcher>>,
    /// Rebuilt slash commands for the active surface.
    pub slash_commands: Vec<Arc<dyn SlashCommand>>,
    /// Rebuilt prompt adornments for the active surface.
    pub prompt_adornments: Vec<Arc<dyn PromptAdornment>>,
    /// Rebuilt live statuses for the active surface.
    pub statuses: Vec<Arc<dyn StatusContribution>>,
    /// Who answers approval requests from now on, when the reloaded config says
    /// differently from what the session started with.
    pub approval: Option<ApprovalReport>,
    /// What the host would have warned about had it started a session on what it
    /// rebuilt.
    pub warnings: Vec<String>,
    /// Runs after `session.reloaded` is committed, before the caller is answered.
    pub on_commit: Option<Box<dyn FnOnce() + Send>>,
}

impl fmt::Debug for SessionRefresh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionRefresh")
            .field("api", &self.api)
            .field("executor", &self.executor)
            .field("plugins", &self.plugins)
            .field("hooks", &self.hooks)
            .finish_non_exhaustive()
    }
}

/// What a reload changed about how commands are confined, which a config edit
/// can do without the person at the session having asked for it.
fn confinement_changes(before: &SandboxPosture, after: &SandboxPosture) -> Vec<String> {
    let mut changes = Vec::new();
    if before.executor != after.executor {
        changes.push(format!(
            "the sandbox executor changed from `{}` to `{}`",
            before.executor, after.executor
        ));
    }
    if before.network != after.network {
        changes.push(format!(
            "the sandbox network policy changed from `{}` to `{}`",
            policy_line(&before.network),
            policy_line(&after.network)
        ));
    }
    changes
}

fn policy_line(network: &NetworkPolicy) -> String {
    let mut text = network.mode.to_string();
    for (label, hosts) in [("allow", &network.allow), ("deny", &network.deny)] {
        if !hosts.is_empty() {
            let _ = write!(text, ", {label}");
            for host in hosts {
                let _ = write!(text, " {host}");
            }
        }
    }
    text
}

/// Rebuilds the host-owned parts of a session for an explicit reload.
pub trait SessionRefresher: Send + Sync {
    /// Re-read config and environment and build everything `settings` still names.
    fn refresh(&self, settings: &SessionSettings) -> Result<SessionRefresh>;
}

/// What a session is configured with once, when it is created.
#[derive(Clone, Debug)]
pub struct SessionSettings {
    pub session_id: SessionId,
    /// The session a plugin spawned this one under, when one did.
    ///
    /// It is written to `session.created`, because the child's own log is the
    /// only place the link survives: rebuilding the index from the log must
    /// not read a child as a session someone started.
    pub parent_id: Option<SessionId>,
    /// How many spawns separate this session from one a person started.
    pub depth: u8,
    pub cwd: String,
    pub model: String,
    /// The configured endpoint name, e.g. `local`.
    pub provider: String,
    /// The encoder serving it, e.g. `chat_completions`.
    pub api: String,
    pub executor: String,
    pub servo_version: String,
    pub plugins: Vec<PluginRef>,
    /// Provider knobs passed through as-is, e.g. `temperature`.
    pub params: serde_json::Map<String, serde_json::Value>,
    /// The reasoning capability the resolved model declares.
    pub reasoning: ReasoningProfile,
    /// The explicit reasoning effort override, when one is set.
    pub reasoning_effort: Option<ReasoningEffort>,
    pub retry: RetryPolicy,
    /// A test that never reads a response blob back leaves this `None`, which
    /// keeps the in-memory ref it always had.
    pub blobs: Option<Arc<dyn BlobStore>>,
    /// The session's command socket, when it hosts plugin commands.
    ///
    /// The session tells it which `bash` call is running, so a plugin invocation
    /// that arrives during one is recorded against it.
    pub dispatcher: Option<Arc<Dispatcher>>,
    /// Where a new provider comes from when the model changes mid-session.
    ///
    /// A session without one cannot switch: it was started with a provider and
    /// no way to build another, which is what a blind resume of a stored log is.
    pub providers: Option<Arc<dyn Providers>>,
    /// The hooks the enabled plugins registered, in registration order.
    pub hooks: Vec<RegisteredHook>,
    /// Per-plugin hook timeouts, from `<id>.hook_timeout_s`.
    pub hook_timeouts: BTreeMap<String, Duration>,
    /// This session's own directory in the store, from which each plugin's
    /// per-session state directory is named. `None` for a session with no
    /// directory of its own, such as a test's.
    pub session_dir: Option<PathBuf>,
}

/// How a turn ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub reason: TurnReason,
    /// The plugin that ended the turn and what it said. Set only when `reason` is
    /// `Stopped`, as the `turn.finished` record is: every other ending has no
    /// plugin behind it.
    pub stopped_by: Option<StoppedBy>,
}

/// The counter a session numbers its turns and messages with.
///
/// A session driven by a surface is owned by the task that runs its turns, and
/// that task has to name a turn before the turn runs, so the counter is shared
/// rather than held: two counters would mint the same id twice.
#[derive(Clone, Debug)]
pub struct Ids(Arc<AtomicU64>);

impl Ids {
    /// A counter whose first id is `prefix_1`.
    #[must_use]
    pub fn new() -> Self {
        Self::starting(1)
    }

    /// A counter whose next id is `prefix_n`.
    #[must_use]
    pub fn starting(n: u64) -> Self {
        Self(Arc::new(AtomicU64::new(n)))
    }

    /// The next id with `prefix`, as `prefix_7`.
    #[must_use]
    pub fn next(&self, prefix: &str) -> String {
        let n = self.0.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}_{n}")
    }
}

impl Default for Ids {
    fn default() -> Self {
        Self::new()
    }
}

/// The record that names a session, and the latch that says it is written.
///
/// A session is a session because it holds a message, so `session.created` goes
/// in when it is first used rather than when it is opened. Two things can use it:
/// the session's own first turn, and a command spawning a child — and the second
/// reaches it from a handle, which cannot see the session it belongs to. The
/// record and the latch live here so that whichever gets there first writes it
/// and the other finds it written: a log whose first record is `child.spawned`
/// is a log no fold can read.
#[derive(Clone, Debug)]
pub struct Identity {
    state: Arc<IdentityState>,
}

#[derive(Debug)]
struct IdentityState {
    /// `session.created` and whatever has to follow it, once the session this
    /// belongs to exists.
    ///
    /// Changed rather than set once, because a model switch before the first
    /// turn is part of what the session is: the record says what it was opened
    /// with until the switch rewrites it, and nothing reads it but a commit.
    record: Mutex<Vec<EventPayload>>,
    /// Whether that record is in the log: committed, or already there because
    /// this session was resumed rather than opened.
    written: AtomicBool,
    /// Held across the write of the record, and by anything that would change it.
    ///
    /// Whether the record is in the log, what a commit of it says, and a switch
    /// that has to fold into it are one decision. A commit that let go of the
    /// record between reading it and writing it would let a second owner append
    /// to a log that does not name the session yet, and a switch that ran between
    /// a commit's read and its write would be in neither the record nor a
    /// `model.changed`. The record's own mutex cannot be this lock: the write
    /// runs under it, and a sink that reads the record would deadlock.
    settling: Mutex<()>,
}

impl Identity {
    /// A record no session has been opened under, for a handle that is built
    /// before the session it starts children for.
    ///
    /// Nothing is written until the session seals it with `Session::share_identity`,
    /// and until then a child cannot be linked to it: a handle that is never given
    /// a session reports that rather than logging a link nothing names.
    #[must_use]
    pub fn pending() -> Self {
        Self {
            state: Arc::new(IdentityState {
                record: Mutex::new(Vec::new()),
                written: AtomicBool::new(false),
                settling: Mutex::new(()),
            }),
        }
    }

    /// An identity the log already has, for a caller that has no record to write.
    ///
    /// A test handle stands in for a session whose first turn has already run;
    /// anything it spawns is linked to a session the log already names.
    #[must_use]
    pub fn created() -> Self {
        Self {
            state: Arc::new(IdentityState {
                record: Mutex::new(Vec::new()),
                written: AtomicBool::new(true),
                settling: Mutex::new(()),
            }),
        }
    }

    fn of(records: Vec<EventPayload>, written: bool) -> Self {
        Self {
            state: Arc::new(IdentityState {
                record: Mutex::new(records),
                written: AtomicBool::new(written),
                settling: Mutex::new(()),
            }),
        }
    }

    /// Say what `session.created` will be.
    ///
    /// The session rewrites this when something it describes changes before the
    /// record is written, so the handle it shares with a command sees the same
    /// answer the session would have written itself.
    fn seal(&self, records: Vec<EventPayload>) {
        *self
            .state
            .record
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = records;
    }

    fn mark_written(&self) {
        self.state.written.store(true, Ordering::SeqCst);
    }

    /// Take the lock that decides what the record says and whether it is written.
    ///
    /// Whoever holds it owns both answers until it is dropped: a commit of the
    /// record and a switch that has to fold into it cannot interleave, so the
    /// switch ends up either in the record or in the `model.changed` after it.
    fn settling(&self) -> MutexGuard<'_, ()> {
        self.state
            .settling
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether the log holds the session's identity.
    #[must_use]
    pub fn written(&self) -> bool {
        self.state.written.load(Ordering::SeqCst)
    }

    /// Commit `session.created`, unless one of this session's owners already has,
    /// and say whether the log names the session.
    ///
    /// One owner writes it and the others wait for that write to land: a second
    /// record would be as unreadable as none, and an owner that claimed the latch
    /// before its write was in the log would let its own records in ahead of it.
    /// `false` means nobody has sealed a record yet, which is the answer a handle
    /// gives when the session it belongs to has not been opened.
    pub fn ensure_created(&self, emitter: &Emitter) -> bool {
        if self.written() {
            return true;
        }
        let _settling = self.settling();
        // A second owner waits here rather than reading a half-settled identity:
        // the latch it would have found true is published only once the record is
        // in the log, so finding it true now means finding the log written.
        if self.written() {
            return true;
        }
        let records = self
            .state
            .record
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if records.is_empty() {
            return false;
        }
        for record in records {
            emitter.commit(record);
        }
        self.mark_written();
        true
    }
}

/// What opening a session found below and beside the log it is resuming.
///
/// The opening runs before anything that can fail, and settles what a killed servo
/// left running: a command may still be writing to the workspace the resume is
/// about to use, and so may one a descendant session left. What it learned is what
/// the resume records, and what the call that was running is told.
#[derive(Clone, Debug, Default)]
pub struct ResumeFindings {
    /// What became of the process groups this session itself left running.
    pub left_behind: Vec<Reaped>,
    /// At least one record of its own could not be settled, or the sessions it
    /// started could not be listed so what they left running was not looked for.
    /// Either leaves the turn's command possibly running whatever `left_behind`
    /// says about the others.
    pub unsettled: bool,
    /// The sessions it started, each with what the opening found of it, which the
    /// resume records against the session it settled them for.
    pub descendants: Vec<crate::recover::Descendant>,
}

/// Closes any questions a finished call left pending, so a background command
/// that outlived the call cannot keep the owner waiting.
struct QuestionCleanup {
    owner: Arc<Approvals>,
    call_id: CallId,
}

impl Drop for QuestionCleanup {
    fn drop(&mut self) {
        self.owner.cancel_questions_for_call(&self.call_id);
    }
}

/// Who supplied the input a turn runs.
///
/// A person's turn is a user message, with `UserMessage` hooks and title
/// derivation. A turn the harness wakes itself for carries a developer message
/// instead: the model reads it as conversation, but it is not someone typing.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum TurnOrigin {
    User,
    Developer { trigger: Option<WakeTrigger> },
}

/// One running conversation.
///
/// Every message it sends, and every result it gets back, is in the event log;
/// the `transcript` here is the same log folded forward, kept so a round does not
/// re-read it.
pub struct Session {
    /// Who answers when a refused command asks to run again or the model asks
    /// a question.
    approvals: Arc<Approvals>,
    /// Timeout clocks of the model calls currently running, shared with the
    /// dispatcher so a question can pause one.
    call_clocks: Arc<CallClocks>,
    /// Whether a person is attached to answer model questions this session.
    owner_questions: bool,
    settings: SessionSettings,
    prompt: Prompt,
    prompt_sha256: Sha256Hex,
    provider: Arc<dyn Provider>,
    shell: Shell,
    emitter: Emitter,
    transcript: Vec<(MsgId, Message)>,
    /// The bytes of every attachment this session has sent or read back, by blob,
    /// so a round that cites one does not read the store again.
    ///
    /// Held for the session's life: one that attaches many large files holds them
    /// all, up to `MAX_BYTES` each. A resumed session fills it a round at a time
    /// and only for what the request cites.
    media: Mutex<Media>,
    /// Whether this turn already said it left attachments out of a request, so a
    /// turn of many rounds says it once.
    degrade_noted: AtomicBool,
    /// The ids a `user.message`, `developer.message`, or `model.response`
    /// committed: the ones a reader of the log can resolve, and so the only ones
    /// a request may cite. A tool message carries its `tool_call_id` instead and
    /// is not among them.
    logged: Vec<MsgId>,
    /// The session's hooks, in run order, with the session they run in.
    hooks: HookChain,
    /// The host boundary that scrubs secrets before anything is stored, shown,
    /// or sent to the model. Inert until a caller installs one.
    redaction: RedactionBoundary,
    /// The record that names this session, and the latch that says it is written.
    ///
    /// Shared with the handle a command spawns children through, because a child
    /// can be started before this session's first turn: whichever of the two
    /// speaks first writes it, and the other finds it written.
    identity: Identity,
    /// Whether `session.start` has been asked. A session that is opened and never
    /// used never announces itself, so its hooks set nothing up.
    announced: bool,
    /// Whether `session.end` has been asked.
    ended: bool,
    /// What announces this session: startup, resume, or reload.
    announce_source: &'static str,
    /// Why the running turn was cancelled: 0 turn, 1 session end.
    cancel_source: Arc<std::sync::atomic::AtomicU8>,
    /// The selector a child session inherits, when a surface installed one.
    selector: Option<ModelSelector>,
    /// The reasoning selector a surface installed, so a change is visible through
    /// the handle that surface drives.
    reasoning_selector: Option<ReasoningSelector>,
    /// The explicit reasoning effort remembered for each provider/model, set
    /// through `/effort` and restored when the session switches back to it.
    reasoning_by_model: BTreeMap<ModelKey, ReasoningEffort>,
    /// The `api` of each model a level was chosen on before the first message,
    /// which the `model.changed` recording that choice has to name.
    api_by_model: BTreeMap<ModelKey, String>,
    /// The counter turns and messages are numbered from, shared with the task
    /// that drives this session so a turn can be named before it runs.
    ids: Ids,
    /// The turn that started and has not finished, when one is open.
    ///
    /// Kept here because the task that drives the turns can unwind inside one: a
    /// provider that panics leaves the log with a `turn.started` and no ending
    /// unless something outside the turn knows which turn it was.
    open: Option<TurnId>,
    /// The calls the reply whose record is being committed announced, from just
    /// before that commit until the transcript holds the reply.
    ///
    /// A sink that panics on the `model.response` it is handed unwinds between
    /// the two, and the log then names calls the transcript does not hold. The
    /// abandonment reads them from here, so the results it synthesizes are the
    /// ones a later resume would otherwise have to invent.
    announcing: Option<Vec<ToolCall>>,
    /// Whether those calls are the announced reply itself, rather than a reply
    /// the transcript already holds.
    ///
    /// The results already in the transcript are then none of their business:
    /// `results_after_current_reply` is scoped by the last assistant message, and
    /// while the record is being handed over that is still the previous reply. A
    /// reused call id would find the old result and count it, leaving a call the
    /// log announces with no result at all.
    just_announcing: bool,
    /// The host-selected context policy shaping the messages each round sends.
    context_policy: Arc<dyn ContextPolicy>,
    /// Where this session publishes its context for the handle a command runs
    /// with, when the host shared one.
    context_share: Option<SharedContext>,
    /// The input tokens the last reply reported for its request. Not read back
    /// from the log on a resume: it is unknown until the first reply lands.
    last_input_tokens: Option<u64>,
    /// Whether the endpoint's last answer refused a request for being longer
    /// than the model's window. Set when that failure ends a turn, replaced by
    /// the next answer from the endpoint, and, like `last_input_tokens`, not read
    /// back from the log on a resume. See [`Session::set_rejected_for_length`].
    rejected_for_length: bool,
    /// Whether the model is offered no tool. See [`Session::disable_tools`].
    tools_disabled: bool,
    /// Whether every call the model makes is refused. See [`Session::refuse_tools`].
    tools_refused: bool,
    /// Whether every request asks for no `response_format`. See
    /// [`Session::omit_response_format`].
    response_format_omitted: bool,
    /// Whether the last reply ended at the output token limit, which a caller
    /// waiting for the whole answer needs to know.
    last_reply_truncated: bool,
    /// Whether that reply was a refusal or one the endpoint's content filter
    /// ended, which a parent must not take for an answer to its task.
    last_reply_refused: bool,
    /// The served models this session has already named in a `served_model`
    /// warning, so a gateway that always answers with the same alias says so once.
    /// In memory only: a resume names an alias again.
    served_models_noted: BTreeSet<String>,
    /// The last non-empty `system_fingerprint` an endpoint reported, which the
    /// next reply's is compared with. Forgotten by a model switch and a reload,
    /// and not read back from the log on a resume.
    last_fingerprint: Option<String>,
    /// The fingerprints a change to has already been reported, so a gateway that
    /// alternates between backends is not reported on every reply.
    fingerprints_noted: BTreeSet<String>,
    /// The user messages that were steered into a turn rather than opening one,
    /// which the log says and the transcript does not.
    steered: BTreeSet<MsgId>,
    /// The host's explicit reload entry point, when one was installed.
    refresher: Option<Arc<dyn SessionRefresher>>,
    /// Whether the first message of this session is sent to the summarizer for a
    /// title. See [`Session::set_auto_title`].
    auto_title: bool,
    /// Input steered into the turn that is running, left by the task that drives
    /// this session and read by the turn at its next round boundary.
    steering: Steering,
    /// What a copy of this session is built from, published for the handle that
    /// has to make one while a turn holds the session.
    aside: AsideSeed,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("session_id", &self.settings.session_id)
            .field("model", &self.settings.model)
            .field("messages", &self.transcript.len())
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Hand background reconciliation done before this session was rebuilt to the
    /// session that will adopt it.
    #[doc(hidden)]
    pub fn remember_background_handoff(
        id: SessionId,
        service: Arc<Background>,
        reconciliation: BackgroundReconciliation,
    ) {
        HANDED_BACKGROUNDS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                id,
                HandedBackground {
                    service,
                    reconciliation,
                },
            );
    }

    /// Take the background reconciliation handed to `id`, if this process has one.
    #[doc(hidden)]
    pub fn take_background_handoff(
        id: &SessionId,
    ) -> Option<(Arc<Background>, BackgroundReconciliation)> {
        HANDED_BACKGROUNDS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id)
            .map(|handed| (handed.service, handed.reconciliation))
    }
    /// Open a session, and commit its `session.created` when it is first used.
    pub fn start(
        settings: SessionSettings,
        prompt: Prompt,
        provider: Arc<dyn Provider>,
        shell: Shell,
        emitter: Emitter,
    ) -> Self {
        let prompt_sha256 = sha256_hex(prompt.text().as_bytes());
        let identity = Identity::of(vec![identity_of(&settings, &prompt_sha256)], false);
        let mut reasoning_by_model = BTreeMap::new();
        let mut api_by_model = BTreeMap::new();
        if let Some(effort) = &settings.reasoning_effort {
            let key = (settings.provider.clone(), settings.model.clone());
            api_by_model.insert(key.clone(), settings.api.clone());
            reasoning_by_model.insert(key, effort.clone());
        }
        let session = Self {
            hooks: chain_for(&settings, emitter.clone()),
            approvals: Arc::default(),
            call_clocks: Arc::default(),
            owner_questions: false,
            redaction: RedactionBoundary::default(),
            settings,
            prompt,
            prompt_sha256,
            provider,
            shell,
            emitter,
            transcript: Vec::new(),
            media: Mutex::new(Media::default()),
            degrade_noted: AtomicBool::new(false),
            logged: Vec::new(),
            identity,
            announced: false,
            ended: false,
            announce_source: "startup",
            cancel_source: Arc::new(std::sync::atomic::AtomicU8::new(0)),
            selector: None,
            reasoning_selector: None,
            reasoning_by_model,
            api_by_model,
            ids: Ids::new(),
            open: None,
            announcing: None,
            just_announcing: false,
            context_policy: Arc::new(IdentityContextPolicy),
            context_share: None,
            last_input_tokens: None,
            rejected_for_length: false,
            tools_disabled: false,
            tools_refused: false,
            response_format_omitted: false,
            last_reply_truncated: false,
            last_reply_refused: false,
            served_models_noted: BTreeSet::new(),
            last_fingerprint: None,
            fingerprints_noted: BTreeSet::new(),
            steered: BTreeSet::new(),
            refresher: None,
            auto_title: false,
            steering: Steering::default(),
            aside: AsideSeed::default(),
        };
        session.install_elicitation();
        session.publish_aside();
        session
    }

    /// Open a stored session again.
    ///
    /// Takes the log as it was found on disk, closes the turn a dead process left
    /// unfinished, and records the resume. The transcript, the ids a request may
    /// cite, and the id counter all come from the log rather than from a
    /// side-channel, so a session that was killed mid-turn continues exactly
    /// where the record says it stopped.
    ///
    /// The log is the one the store found on disk, together with what a torn tail
    /// cost, which is recorded so a reader can say a line was lost.
    ///
    /// A command the dead process left running is stopped before this is called,
    /// and `findings` is what the caller found: the commands this session is
    /// about to run would otherwise race the previous one for the same files, and
    /// the log says the previous one is over. Taking the outcomes as a parameter
    /// is what lets the frontend reconcile before anything that can fail first.
    // The constructor is `start`'s plus the log and what the opening found: the
    // findings are already one parameter, and the rest are what a session is made of.
    #[allow(clippy::too_many_arguments)]
    pub fn resume(
        mut settings: SessionSettings,
        prompt: Prompt,
        provider: Arc<dyn Provider>,
        mut shell: Shell,
        emitter: Emitter,
        log: &crate::recover::StoredLog,
        findings: ResumeFindings,
    ) -> Self {
        let ResumeFindings {
            left_behind,
            unsettled,
            descendants,
        } = findings;
        let recovery = repair(
            &emitter,
            log,
            leftover_of(&left_behind, unsettled),
            &descendants,
        );
        let dropped_bytes = log.dropped_bytes;

        let prompt_sha256 = sha256_hex(prompt.text().as_bytes());
        let recorded = fold(log.events.iter().cloned()).session;
        // Only a choice the log did not record is worth saying again: the whole
        // point of each field is that this run differs from the one that was
        // stored, which is what `-m` or a different endpoint on a resume does.
        // Model and provider are compared on their own, so a provider-only
        // override is recorded too.
        let (model, provider_name) = match recorded.as_ref() {
            Some(info) => (
                (info.model != settings.model).then(|| settings.model.clone()),
                (info.provider != settings.provider).then(|| settings.provider.clone()),
            ),
            None => (None, None),
        };
        let recorded_effort = recorded
            .as_ref()
            .and_then(|info| info.reasoning_effort.clone());
        let current_key = (settings.provider.clone(), settings.model.clone());
        let mut reasoning_by_model = reasoning_memory(&log.events);
        let flag_effort = settings
            .reasoning_effort
            .clone()
            .filter(|effort| settings.reasoning.supports(effort));
        // The target's own memory, never the last recorded override: a process
        // that died between `model.changed` and `reasoning.changed` leaves the
        // previous model's level as the recorded one.
        let retained = flag_effort.clone().or_else(|| {
            reasoning_by_model
                .get(&current_key)
                .cloned()
                .filter(|effort| settings.reasoning.supports(effort))
        });
        // A flag is recorded against the model it was given for, even when it
        // matches the level the log last recorded for another one.
        let resumed_effort = flag_effort.clone().filter(|flag| {
            recorded_effort.as_ref() != Some(flag)
                || reasoning_by_model.get(&current_key) != Some(flag)
        });
        let withdrawn = retained.is_none() && reasoning_by_model.contains_key(&current_key);
        let after_resume = resumed_effort.clone().or_else(|| recorded_effort.clone());
        settings.reasoning_effort = retained.clone();
        match &retained {
            Some(effort) => {
                reasoning_by_model.insert(current_key, effort.clone());
            }
            None => {
                reasoning_by_model.remove(&current_key);
            }
        }
        let cache_note = (settings.reasoning.caching != CacheMode::None)
            .then(|| {
                resume_cache_causes(
                    &log.events,
                    recorded.as_ref(),
                    &prompt_sha256,
                    &settings.api,
                    provider.known_encoder_version(),
                )
            })
            .and_then(|causes| cache_reset_note(&causes));
        emitter.commit(EventPayload::SessionResumed {
            recovered_events: recovery.last_seq + recovery.repair.len() as u64,
            dropped_bytes,
            servo_version: settings.servo_version.clone(),
            system_prompt_sha256: prompt_sha256.clone(),
            system_prompt_blob: blob_ref(&prompt_sha256),
            model,
            provider: provider_name,
            reasoning_effort: resumed_effort,
        });
        if retained != after_resume || withdrawn {
            emitter.commit(EventPayload::ReasoningChanged {
                reasoning_effort: retained,
            });
        }
        if let Some(message) = cache_note {
            emitter.commit(EventPayload::Warning {
                code: "prompt_cache".to_owned(),
                message,
            });
        }

        // A record can only belong to the call the log says was running, and the
        // group it named is a fact the transcript would otherwise lose: the
        // interrupted result claims nothing about the shell.
        record_reaped(&emitter, &left_behind, None);
        // The sessions below this one are written here and nowhere above them: the
        // resumed session's log is the one the person and the model read, and a
        // middle level does not repeat what a grandchild left.
        record_descendants(&emitter, &descendants);
        let handoff = Self::take_background_handoff(&settings.session_id);
        let background = match &handoff {
            Some((_, reconciliation)) => reconciliation.clone(),
            None => shell
                .background()
                .map(|service| service.reconcile())
                .unwrap_or_default(),
        };
        report_background(&emitter, &background);
        if let Some((service, _)) = handoff {
            shell.adopt_background(Some(Arc::clone(&service)));
            ADOPTED_BACKGROUNDS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(settings.session_id.clone(), Arc::downgrade(&service));
        }

        // `fold` reads payloads only, so the repairs go in unnumbered rather than
        // through a second clock read to stamp them.
        let repaired: Vec<servo_agent_sdk::Event> = log
            .events
            .iter()
            .cloned()
            .chain(
                recovery
                    .repair
                    .iter()
                    .cloned()
                    .map(servo_agent_sdk::Event::transient),
            )
            .collect();
        // Which messages were steered into a turn is the log's to say: the folded
        // transcript keeps them as the user messages they are.
        let steered: BTreeSet<MsgId> = repaired
            .iter()
            .filter_map(|event| match &event.payload {
                EventPayload::UserMessage {
                    msg_id,
                    steered: true,
                    ..
                } => Some(msg_id.clone()),
                _ => None,
            })
            .collect();
        let snapshot = fold(repaired);

        let identity = Identity::of(vec![identity_of(&settings, &prompt_sha256)], true);
        let mut session = Self {
            hooks: chain_for(&settings, emitter.clone()),
            approvals: Arc::default(),
            call_clocks: Arc::default(),
            owner_questions: false,
            redaction: RedactionBoundary::default(),
            settings,
            prompt,
            prompt_sha256,
            provider,
            shell,
            emitter,
            transcript: Vec::new(),
            media: Mutex::new(Media::default()),
            degrade_noted: AtomicBool::new(false),
            logged: Vec::new(),
            identity,
            announced: false,
            ended: false,
            announce_source: "resume",
            cancel_source: Arc::new(std::sync::atomic::AtomicU8::new(0)),
            selector: None,
            reasoning_selector: None,
            reasoning_by_model,
            api_by_model: BTreeMap::new(),
            ids: Ids::starting(recovery.last_counter + 1),
            open: None,
            announcing: None,
            just_announcing: false,
            context_policy: Arc::new(IdentityContextPolicy),
            context_share: None,
            last_input_tokens: None,
            rejected_for_length: false,
            tools_disabled: false,
            tools_refused: false,
            response_format_omitted: false,
            last_reply_truncated: false,
            last_reply_refused: false,
            served_models_noted: BTreeSet::new(),
            last_fingerprint: None,
            fingerprints_noted: BTreeSet::new(),
            steered: BTreeSet::new(),
            refresher: None,
            auto_title: false,
            steering: Steering::default(),
            aside: AsideSeed::default(),
        };
        session.steered = steered;
        for (id, message) in snapshot.ids.into_iter().zip(snapshot.messages) {
            match id {
                Some(id) => {
                    session.logged.push(id.clone());
                    session.transcript.push((id, message));
                }
                // A tool result is cited by its `tool_call_id`, never by a message
                // id, so a fresh one is enough to keep the pair whole.
                None => {
                    let id = MsgId::from(session.mint("msg"));
                    session.transcript.push((id, message));
                }
            }
        }
        session.install_elicitation();
        session.publish_aside();
        session
    }

    /// Install the reentrant MCP elicitation service on this session's hooks.
    fn install_elicitation(&self) {
        let service = Arc::new(elicit::ElicitationService::new(
            Arc::clone(&self.approvals),
            Arc::clone(&self.call_clocks),
            self.emitter.clone(),
            self.ids.clone(),
            self.hooks.session_state(),
        ));
        self.hooks.set_elicitation(service);
    }

    /// The id of the session, which is also the name of its store directory.
    #[must_use]
    pub fn id(&self) -> &SessionId {
        &self.settings.session_id
    }

    /// The directory the session runs in.
    ///
    /// A plugin's child inherits it when its spec names none, and the session that
    /// starts a child resolves that before the child exists.
    #[must_use]
    pub fn cwd(&self) -> &str {
        &self.settings.cwd
    }

    /// The session's own directory in the store, when it has one.
    ///
    /// A plugin's child resolves it for the handle the plugin keeps, because the
    /// handle is built from what the child came up with.
    #[must_use]
    pub fn session_dir(&self) -> Option<&std::path::Path> {
        self.settings.session_dir.as_deref()
    }

    /// The session-owned background process service, when the shell has one.
    #[must_use]
    pub fn background(&self) -> Option<Arc<crate::Background>> {
        self.shell.background()
    }

    /// The emitter this session's events go through.
    ///
    /// A plugin's child session needs its own, so that `child.spawned` for a
    /// grandchild lands in the log of the session that started it.
    #[must_use]
    pub fn emitter(&self) -> &Emitter {
        &self.emitter
    }

    /// The commands a command of this session can start, which are the ones its
    /// dispatcher installed a shim for. A child's filter narrows this set.
    #[must_use]
    pub fn commands(&self) -> Vec<String> {
        self.settings
            .dispatcher
            .as_ref()
            .map_or_else(Vec::new, |dispatcher| dispatcher.commands())
    }

    /// The model this session asks, as `provider/model`.
    ///
    /// A plugin's child inherits it when its spec names none: a delegated session
    /// that asks a different model than the one that delegated is a surprise, and
    /// a model named only on the command line would otherwise be lost.
    #[must_use]
    pub fn model_selector(&self) -> String {
        format!("{}/{}", self.settings.provider, self.settings.model)
    }

    /// The model this session asks now.
    #[must_use]
    pub fn model_choice(&self) -> ModelChoice {
        ModelChoice {
            provider: self.settings.provider.clone(),
            model: self.settings.model.clone(),
            api: self.settings.api.clone(),
        }
    }

    /// Switch the model, and the provider that serves it, for the next turn.
    ///
    /// The switch is a committed `model.changed`, so a reader of the log can tell
    /// which model produced which turns, and a resume starts on the last one. A
    /// turn in flight is not touched: the provider is replaced between turns, and
    /// the reply already asked for is finished by the provider that was asked.
    ///
    /// The live model changes only once the record is committed. A log that
    /// cannot be written leaves the session on the model it was using, because
    /// otherwise a resume would come back on the old one and the switch would be
    /// undone without saying so.
    ///
    /// A session that has not started yet records nothing: picking a model before
    /// saying anything is not a reason to bring a session into being, and the
    /// `session.created` the first message commits names the model it chose. Model
    /// switch hooks run only for a started session, since their completion records
    /// belong to its log.
    pub async fn set_model(&mut self, spec: &str) -> Result<ModelChoice> {
        self.set_model_with_cancel(spec, None).await
    }

    pub(crate) async fn set_model_with_cancel(
        &mut self,
        spec: &str,
        cancel: Option<&CancellationToken>,
    ) -> Result<ModelChoice> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(Error::Invalid(
                "the model switch was interrupted".to_owned(),
            ));
        }
        let Some(prepared) = self.prepare_model_switch(spec)? else {
            return Ok(self.model_choice());
        };
        let started = self.identity.written();
        let from = serde_json::json!({
            "provider": self.settings.provider,
            "model": self.settings.model,
        });
        let to = serde_json::json!({
            "provider": prepared.choice.provider,
            "model": prepared.choice.model,
        });
        let reasoning_changed = prepared.effort_changed || prepared.withdrawn;
        let mut payload = HookPayload::new(HookPoint::PreModelSwitch);
        payload.from = Some(from.clone());
        payload.to = Some(to.clone());
        payload.reasoning_changed = Some(reasoning_changed);
        let verdict = if started {
            self.hooks
                .run(HookEvent::Observed { payload: &payload }, cancel)
                .await
        } else {
            Verdict::Continue
        };
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(Error::Invalid(
                "the model switch was interrupted".to_owned(),
            ));
        }
        if let Verdict::Block { plugin, reason } = verdict {
            let message = if reason.is_empty() {
                format!("model switch blocked by {plugin}")
            } else {
                format!("model switch blocked by {plugin}: {reason}")
            };
            return Err(Error::Invalid(message));
        }
        let PreparedModelSwitch {
            provider,
            choice,
            reasoning,
            redaction,
            target,
            retained,
            effort_changed,
            withdrawn,
        } = prepared;
        self.redaction.add_seeds(redaction);
        // The check and the seal are one critical section with a commit of the
        // record: a commit landing between them would write the old model and
        // nothing would say the session switched, so this waits for it and then
        // writes the switch, or seals into a record the commit has not taken yet.
        {
            let identity = self.identity.clone();
            let _settling = identity.settling();
            if self.identity.written() {
                self.emitter.commit(EventPayload::ModelChanged {
                    provider: choice.provider.clone(),
                    model: choice.model.clone(),
                    api: choice.api.clone(),
                });
                if effort_changed || withdrawn {
                    self.emitter.commit(EventPayload::ReasoningChanged {
                        reasoning_effort: retained.clone(),
                    });
                }
                if let Some(error) = self.emitter.failure() {
                    return Err(store_error(error));
                }
            }
            if withdrawn {
                self.reasoning_by_model.remove(&target);
            }
            self.settings.model = choice.model.clone();
            self.settings.provider = choice.provider.clone();
            self.settings.api = choice.api.clone();
            self.settings.reasoning = reasoning;
            if effort_changed {
                self.settings.reasoning_effort = retained;
            }
            self.provider = provider;
            // Another model answers from another backend.
            self.last_fingerprint = None;
            // A switch before the first turn is part of what this session is, so the
            // record waiting to be written says the model it was switched to.
            self.identity.seal(self.identity_records());
        }
        if let Some(selector) = &self.selector {
            selector.set(self.model_selector());
        }
        self.sync_reasoning();
        self.publish_aside();
        let mut payload = HookPayload::new(HookPoint::PostModelSwitch);
        payload.from = Some(from);
        payload.to = Some(to);
        payload.reasoning_changed = Some(reasoning_changed);
        if started {
            let _ = self
                .hooks
                .run(HookEvent::Observed { payload: &payload }, cancel)
                .await;
        }
        Ok(choice)
    }

    /// Resolve, validate, and detect a no-op switch without changing the session.
    fn prepare_model_switch(&self, spec: &str) -> Result<Option<PreparedModelSwitch>> {
        let providers = self.settings.providers.as_ref().ok_or_else(|| {
            Error::Other("this session cannot change model: it was started without one".to_owned())
        })?;
        let (provider, choice, reasoning, redaction) = providers.resolve_with_redaction(spec)?;
        if choice == self.model_choice() {
            return Ok(None);
        }
        let target = (choice.provider.clone(), choice.model.clone());
        let remembered = self.reasoning_by_model.get(&target).cloned();
        let retained = remembered
            .clone()
            .filter(|effort| reasoning.supports(effort));
        if let Some(effort) = retained.as_ref().or(reasoning.default.as_ref()) {
            provider
                .accepts_reasoning_effort(effort)
                .map_err(|error| Error::Invalid(error.to_string()))?;
        }
        let effort_changed = self.settings.reasoning_effort != retained;
        let withdrawn = remembered.is_some() && retained.is_none();
        Ok(Some(PreparedModelSwitch {
            provider,
            choice,
            reasoning,
            redaction,
            target,
            retained,
            effort_changed,
            withdrawn,
        }))
    }

    /// The reasoning effort the next turn will ask for, and the levels the
    /// current model supports.
    #[must_use]
    pub fn reasoning_info(&self) -> ReasoningInfo {
        let effort = self
            .settings
            .reasoning_effort
            .as_ref()
            .or(self.settings.reasoning.default.as_ref())
            .map(|effort| effort.as_str().to_owned());
        let supported = self
            .settings
            .reasoning
            .supported
            .iter()
            .map(|effort| effort.as_str().to_owned())
            .collect();
        ReasoningInfo { effort, supported }
    }

    /// The effort the next model request carries, if any.
    fn effective_effort(&self) -> Option<&ReasoningEffort> {
        self.settings
            .reasoning_effort
            .as_ref()
            .or(self.settings.reasoning.default.as_ref())
    }

    fn sync_reasoning(&self) {
        if let Some(selector) = &self.reasoning_selector {
            selector.set(self.reasoning_info());
        }
        // The window is the same per-model profile as the levels, so every change
        // that moves one moves the other: a switch, a reload, and a resume.
        self.sync_context();
    }

    /// Offer the model no tool from here on, and refuse any call it makes anyway.
    ///
    /// For a session that reads text it must not act on. The loop is unchanged: the
    /// request simply carries no tool, and a call that arrives is answered with a
    /// refusal so the conversation stays valid.
    pub fn disable_tools(&mut self) {
        self.tools_disabled = true;
        self.publish_aside();
        self.publish_prompt();
    }

    /// Ask for no `response_format` from here on.
    ///
    /// For a summarizer child: its answer is prose that replaces history, and the
    /// format the person configured for the model's own answers would force it
    /// into that shape. Every request carries a `null` rather than no key,
    /// because the encoder would otherwise merge in one the endpoint's
    /// `extra_body` sets.
    pub(crate) fn omit_response_format(&mut self) {
        self.response_format_omitted = true;
    }

    /// The cell a copy of this session is built from, for the handle that holds
    /// no way into the session itself.
    pub(crate) fn aside_seed(&self) -> AsideSeed {
        self.aside.clone()
    }

    /// Publish what a copy of this session is built from, as it stands now.
    ///
    /// Called wherever any of it changes, because the handle that reads it does so
    /// while a turn owns the session: a copy cut from a stale one would ask the
    /// model something the session no longer does.
    fn publish_aside(&self) {
        self.aside.publish(Seed {
            settings: SessionSettings {
                // A copy runs nothing and answers nobody who could be hooked, so
                // it takes the session's identity and none of its wiring.
                hooks: Vec::new(),
                hook_timeouts: BTreeMap::new(),
                dispatcher: None,
                providers: None,
                blobs: None,
                ..self.settings.clone()
            },
            blobs: self.settings.blobs.as_ref().map(Arc::downgrade),
            prompt: self.prompt.clone(),
            provider: Arc::clone(&self.provider),
            context_policy: Arc::clone(&self.context_policy),
            redaction: self.redaction.clone(),
            tools_disabled: self.tools_disabled,
        });
    }

    /// Answer every call the model makes with a refusal, and offer the tool anyway.
    ///
    /// For a session that must not act but has to ask the model the way another
    /// does: the schema is part of the request a provider caches its prefix over,
    /// so removing it, as [`disable_tools`](Self::disable_tools) does, would make
    /// the two sessions' requests differ from the first byte after the prompt.
    pub(crate) fn refuse_tools(&mut self) {
        self.tools_refused = true;
        self.publish_prompt();
    }

    /// Whether the last turn's final reply stopped at the output token limit.
    #[must_use]
    pub fn last_reply_truncated(&self) -> bool {
        self.last_reply_truncated
    }

    /// Whether the last turn's final reply was a refusal or was ended by the
    /// endpoint's content filter.
    #[must_use]
    pub fn last_reply_refused(&self) -> bool {
        self.last_reply_refused
    }

    /// Hand the hooks the handle a command running in this session is given, so a
    /// hook can start a child or edit the context as a command can.
    pub fn set_session_handle(&mut self, handle: Arc<dyn servo_agent_sdk::SessionHandle>) {
        self.hooks.set_session_handle(handle);
    }

    /// The reentrant hook runner this session's chain exposes to its command handle.
    #[must_use]
    pub fn hook_runner(&self) -> Arc<dyn servo_agent_sdk::HookRunner> {
        self.hooks.runner()
    }

    /// Hand the session the cell a command's handle reads its context from.
    pub fn share_context(&mut self, shared: &SharedContext) {
        self.context_share = Some(shared.clone());
        self.sync_context();
        self.publish_prompt();
    }

    /// Publish the prompt the next request carries and what it costs, for a surface
    /// that shows it. Called when the cell is shared and whenever the prompt or the
    /// tools it travels with change, because the cell is read while a turn runs and
    /// the session cannot be asked then.
    fn publish_prompt(&self) {
        let Some(shared) = &self.context_share else {
            return;
        };
        let tools: Vec<PromptSize> = self
            .request_tools()
            .iter()
            .map(|tool| {
                let bytes = serde_json::to_vec(tool).map_or(0, |json| json.len());
                PromptSize::new(tool.function.name.clone(), bytes, estimate_tokens(bytes))
            })
            .collect();
        let mut report = PromptReport::default();
        // A request redacts its system prompt with the values the boundary knows when it
        // is sent, so the report is redacted the same way as it is published: what it
        // shows is what a request sent now would carry.
        let mut text = self.prompt.text().to_owned();
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut text);
        }
        report.text = text;
        report.contributions = self
            .prompt
            .sizes()
            .iter()
            .map(|size| PromptSize::new(size.id.clone(), size.bytes, size.tokens))
            .collect();
        report.tools = tools;
        report.total_tokens = self.prompt.total_tokens();
        report.base_tokens = self.prompt.base_tokens();
        report.base_budget_tokens = BASE_PROMPT_MAX_TOKENS;
        report.system_prompt_warn_limit = self.prompt.system_prompt_warn_limit();
        report.warning = self.prompt.budget_warning();
        shared.set_prompt(report);
    }

    /// The tool definitions a request carries before a hook has had its say: the
    /// `bash` tool, or none for a session started without tools.
    fn request_tools(&self) -> Vec<ToolDefinition> {
        if self.tools_disabled {
            Vec::new()
        } else {
            ToolDefinition::bash()
        }
    }

    /// Tell the hooks the model and its window and publish the context a command
    /// can read, as the transcript stands now.
    fn sync_context(&self) {
        self.hooks
            .set_model(&self.settings.provider, &self.settings.model);
        self.hooks
            .set_context_window(self.settings.reasoning.context_window);
        if let Some(shared) = &self.context_share {
            shared.sync_transcript(&self.transcript);
            shared.set(ContextInfo {
                entries: self.context_entries(),
                last_input_tokens: self.last_input_tokens,
                limit: self.settings.reasoning.context_window,
                edits: Vec::new(),
                prompt_cache: self.settings.reasoning.caching != CacheMode::None,
                rejected_for_length: self.rejected_for_length,
            });
        }
    }

    /// Record whether the endpoint's last answer refused the request for its
    /// length, for the two readers that need it.
    ///
    /// `context usage` reads it from the published [`ContextInfo`]. A meter that
    /// must name the failure on the next reply cannot, because that reply clears
    /// it, so the `model.response` hooks read the same fact from their context
    /// and clear happens after they have run. An over-limit failure produces no
    /// reply, so no hook point sees it directly and none is added for it.
    fn set_rejected_for_length(&mut self, rejected: bool) {
        self.rejected_for_length = rejected;
        self.hooks.set_rejected_for_length(rejected);
        self.sync_context();
    }

    /// The messages an edit can name. A tool result has no id of its own, so its
    /// size is counted into the assistant message that made the call.
    fn context_entries(&self) -> Vec<ContextEntry> {
        // A message is addressable once the log holds it: the ids the session
        // logged are in transcript order, so one cursor walks them as the
        // transcript does, and a tool result is never one of them.
        let mut logged = 0;
        let addressable = self.transcript.iter().map(|(id, message)| {
            let held =
                !matches!(message, Message::Tool { .. }) && self.logged.get(logged) == Some(id);
            if held {
                logged += 1;
            }
            (held.then_some(id), message)
        });
        crate::fold::sized(addressable)
            .into_iter()
            .map(|size| ContextEntry {
                steered: self.steered.contains(&size.id),
                id: size.id,
                role: size.role,
                bytes: size.bytes,
            })
            .collect()
    }

    /// Hand the session the selector a surface reads the reasoning effort from.
    pub fn share_reasoning(&mut self, selector: &ReasoningSelector) {
        selector.set(self.reasoning_info());
        self.reasoning_selector = Some(selector.clone());
    }

    /// The selector this session uses now, for another handle on the same effort.
    #[must_use]
    pub fn shared_reasoning(&self) -> ReasoningSelector {
        self.reasoning_selector
            .clone()
            .unwrap_or_else(|| ReasoningSelector::new(self.reasoning_info()))
    }

    /// Ask the next turns to use `effort`, or clear the override with `None` and
    /// fall back to the model's configured default.
    ///
    /// The change applies between turns: a turn in flight keeps the request it
    /// already built, and the record is committed before the live session moves.
    /// A level the current model does not declare, or the encoder cannot carry,
    /// is refused with the supported set.
    pub fn set_reasoning(&mut self, effort: Option<&str>) -> Result<ReasoningInfo> {
        let requested = match effort {
            Some(raw) => {
                let parsed = ReasoningEffort::parse(raw).map_err(Error::Invalid)?;
                self.check_supported(&parsed)?;
                Some(parsed)
            }
            None => None,
        };
        if requested == self.settings.reasoning_effort {
            self.remember_reasoning(&requested);
            return Ok(self.reasoning_info());
        }
        if let Some(effort) = &requested {
            self.check_encoder(effort)?;
        }
        let identity = self.identity.clone();
        let _settling = identity.settling();
        if self.identity.written() {
            self.emitter.commit(EventPayload::ReasoningChanged {
                reasoning_effort: requested.clone(),
            });
            if let Some(error) = self.emitter.failure() {
                return Err(store_error(error));
            }
        }
        self.remember_reasoning(&requested);
        self.settings.reasoning_effort = requested;
        self.identity.seal(self.identity_records());
        self.sync_reasoning();
        self.publish_aside();
        Ok(self.reasoning_info())
    }

    /// Remember or clear the explicit effort for the model this session asks.
    fn remember_reasoning(&mut self, effort: &Option<ReasoningEffort>) {
        let key = (self.settings.provider.clone(), self.settings.model.clone());
        match effort {
            Some(effort) => {
                self.api_by_model
                    .insert(key.clone(), self.settings.api.clone());
                self.reasoning_by_model.insert(key, effort.clone());
            }
            None => {
                self.reasoning_by_model.remove(&key);
            }
        }
    }

    /// What the first commit writes: `session.created` for the model in use,
    /// then, when levels were chosen on other models before the first message,
    /// the switches that replay them and the return to this one. `session.created`
    /// holds one level, so a resume would otherwise forget the rest.
    fn identity_records(&self) -> Vec<EventPayload> {
        let mut records = vec![identity_of(&self.settings, &self.prompt_sha256)];
        let current = (self.settings.provider.clone(), self.settings.model.clone());
        for (key, effort) in &self.reasoning_by_model {
            let Some(api) = self.api_by_model.get(key).filter(|_| *key != current) else {
                continue;
            };
            records.push(EventPayload::ModelChanged {
                provider: key.0.clone(),
                model: key.1.clone(),
                api: api.clone(),
            });
            records.push(EventPayload::ReasoningChanged {
                reasoning_effort: Some(effort.clone()),
            });
        }
        if records.len() > 1 {
            records.push(EventPayload::ModelChanged {
                provider: current.0,
                model: current.1,
                api: self.settings.api.clone(),
            });
            records.push(EventPayload::ReasoningChanged {
                reasoning_effort: self.settings.reasoning_effort.clone(),
            });
        }
        records
    }

    /// Refuse an effort the current model does not declare.
    fn check_supported(&self, effort: &ReasoningEffort) -> Result<()> {
        if self.settings.reasoning.supports(effort) {
            return Ok(());
        }
        Err(Error::Invalid(unsupported_effort_message(
            &self.settings.provider,
            &self.settings.model,
            effort,
            &self.settings.reasoning,
        )))
    }

    /// Refuse an effort the current provider cannot carry.
    fn check_encoder(&self, effort: &ReasoningEffort) -> Result<()> {
        self.provider
            .accepts_reasoning_effort(effort)
            .map_err(|error| Error::Invalid(error.to_string()))
    }

    /// Refuse an effort the current model or provider cannot carry.
    fn accept_effort(&self, effort: &ReasoningEffort) -> Result<()> {
        self.check_supported(effort)?;
        self.check_encoder(effort)
    }

    /// Hand the session the selector a child session inherits.
    ///
    /// A plugin that starts a child names it from the handle it holds, and the
    /// handle cannot read the session, so the two agree through this. Installing
    /// it also writes the model the session asks now, so a switch made before it
    /// was installed is not lost.
    pub fn share_model(&mut self, selector: &ModelSelector) {
        selector.set(self.model_selector());
        self.selector = Some(selector.clone());
    }

    /// Say who answers this session's approval requests. Until then nobody is
    /// asked and every request is refused.
    pub fn set_approvals(&mut self, report: ApprovalReport) {
        self.approvals.set_report(report);
    }

    /// Say that a person is attached to this session and can answer model
    /// questions. Without this, `ask-user` is neither visible nor able to wait.
    pub fn enable_owner_questions(&mut self) {
        self.owner_questions = true;
        if let Some(dispatcher) = self.settings.dispatcher.as_ref() {
            dispatcher.install_questions(
                Arc::clone(&self.approvals),
                Arc::clone(&self.call_clocks),
                self.ids.clone(),
            );
        }
    }

    /// Title this session from its first message.
    ///
    /// When on, the first message of a session that starts from nothing is sent
    /// to the summarizer role, which answers with a few words, and the answer is
    /// committed as a generated `session.renamed`. The request runs beside the
    /// turn and never waits for it or holds it up, and it is best effort: a model
    /// that cannot be reached, or answers with nothing, leaves the first line of
    /// the message as the title. A resumed or forked session already has a
    /// transcript, so it is never titled again, and a person's own name is never
    /// replaced by it.
    ///
    /// Off for a session that is not built from a host with a summarizer role.
    pub fn set_auto_title(&mut self, on: bool) {
        self.auto_title = on;
    }

    /// Start the title request for the first message, once, without waiting for
    /// it.
    fn title_from(&mut self, prompt: &str) {
        if !std::mem::take(&mut self.auto_title) || self.settings.depth > 0 {
            return;
        }
        let Some(providers) = self.settings.providers.clone() else {
            return;
        };
        let emitter = self.emitter.clone();
        let identity = self.identity.clone();
        let prompt = prompt.to_owned();
        tokio::spawn(async move {
            // A title that cannot be had is not an event: the session is fine and
            // the first line of its first message is still its title.
            let Ok(title) = crate::titler::generate(&*providers, &prompt).await else {
                return;
            };
            // The record that names the session is in the log before a name can
            // follow it, and a session that has ended takes no more.
            if identity.written() && emitter.failure().is_none() {
                emitter.commit(EventPayload::SessionRenamed {
                    title,
                    generated: true,
                });
            }
        });
    }

    pub(crate) fn approvals(&self) -> Arc<Approvals> {
        Arc::clone(&self.approvals)
    }

    /// Where the task that drives this session leaves input for the running turn.
    pub(crate) fn steering(&self) -> Steering {
        self.steering.clone()
    }

    /// Install the host's redaction boundary.
    ///
    /// The live redaction boundary, shared with handles and the host.
    #[must_use]
    pub(crate) fn redaction(&self) -> RedactionBoundary {
        self.redaction.clone()
    }

    /// The callers that compose plugins apply [`RedactionBoundary::redact_prompt`]
    /// to the prompt before [`Session::start`] or [`Session::resume`], so the
    /// stored prompt blob and its hash already match what the model sees; this
    /// wires the same boundary into every runtime commit and display boundary.
    pub fn set_redaction(&mut self, redaction: RedactionBoundary) {
        if let Some(dispatcher) = self.settings.dispatcher.as_ref() {
            dispatcher.set_redaction(redaction.clone());
        }
        self.shell.withhold(redaction.withheld());
        self.hooks.set_redaction(&redaction);
        self.redaction = redaction;
        self.publish_aside();
    }

    /// Record which plugins' hooks fault in `shared`, so the handles built over it
    /// answer [`SessionHandle::hooks_active`] from what this session's chain writes.
    pub fn share_faults(&mut self, shared: &crate::HookFaults) {
        self.hooks.share_faults(shared);
    }

    /// The faults this session's chain records, for a handle made after it.
    #[must_use]
    pub fn faults(&self) -> crate::HookFaults {
        self.hooks.faults()
    }

    /// The selector this session asks now, for another handle on the same model.
    ///
    /// A session with no shared selector hands back a snapshot, so a child of a
    /// child still starts on the model its parent is using.
    #[must_use]
    pub fn shared_model(&self) -> ModelSelector {
        self.selector
            .clone()
            .unwrap_or_else(|| ModelSelector::new(self.model_selector()))
    }

    /// The transcript a provider would be sent next.
    #[must_use]
    pub fn messages(&self) -> Vec<Message> {
        self.transcript
            .iter()
            .map(|(_, message)| message.clone())
            .collect()
    }

    /// Install the host-selected context policy.
    pub fn set_context_policy(&mut self, policy: Arc<dyn ContextPolicy>) {
        self.context_policy = policy;
        self.publish_aside();
    }

    /// Install the host's explicit reload entry point.
    pub fn set_refresher(&mut self, refresher: Arc<dyn SessionRefresher>) {
        self.refresher = Some(refresher);
    }

    /// Builder form of [`set_context_policy`](Self::set_context_policy).
    #[must_use]
    pub fn with_context_policy(mut self, policy: Arc<dyn ContextPolicy>) -> Self {
        self.set_context_policy(policy);
        self
    }

    /// Builder form of [`set_refresher`](Self::set_refresher).
    #[must_use]
    pub fn with_refresher(mut self, refresher: Arc<dyn SessionRefresher>) -> Self {
        self.set_refresher(refresher);
        self
    }

    /// The snapshot a context policy sees for the current transcript.
    fn context_snapshot(&self) -> servo_agent_sdk::SessionSnapshot {
        let mut ids = Vec::with_capacity(self.transcript.len());
        let mut logged = 0;
        for (id, _) in &self.transcript {
            if self.logged.get(logged) == Some(id) {
                ids.push(Some(id.clone()));
                logged += 1;
            } else {
                ids.push(None);
            }
        }
        servo_agent_sdk::SessionSnapshot {
            session: Some(self.info()),
            messages: self.messages(),
            ids,
            last_message_id: self.logged.last().cloned(),
            ..self.emitter.history()
        }
    }

    /// Explicitly reload config, plugins, the prompt, and session wiring.
    ///
    /// The host refresher builds everything first; nothing on the session
    /// changes until the prompt blob is stored, the replacement shims are
    /// installed, and (for a started session) `session.reloaded` is committed.
    /// A failure at any step leaves the previous state in place.
    ///
    /// The level chosen with `/effort` is kept while the reloaded model still
    /// declares it, and withdrawn otherwise, as a switch and a resume do. A
    /// level the reloaded provider cannot carry refuses the reload.
    pub async fn reload(&mut self) -> Result<ReloadReport> {
        let refresher = self.refresher.clone().ok_or_else(|| {
            Error::Other("this session has no reload wiring installed".to_owned())
        })?;
        let mut refresh = refresher.refresh(&self.settings)?;
        // A key resolved for a model since switched away from is still in the
        // transcript, so the new boundary has to know it before it redacts
        // anything, the rebuilt prompt included. It keeps this session's
        // redactor when the reloaded set brought none.
        refresh.redaction.inherit_from(&self.redaction);
        refresh.shell.withhold(refresh.redaction.withheld());
        refresh.prompt = refresh.redaction.redact_prompt(&refresh.prompt);
        let prompt_sha256 = sha256_hex(refresh.prompt.text().as_bytes());
        let stored = match &self.settings.blobs {
            Some(store) => Some(store.write(refresh.prompt.text().as_bytes())?),
            None => None,
        };
        let prompt_blob = stored.unwrap_or_else(|| blob_ref(&prompt_sha256));

        let chosen = self.settings.reasoning_effort.clone();
        let retained = chosen
            .clone()
            .filter(|effort| refresh.reasoning.supports(effort));
        if let Some(effort) = retained.as_ref().or(refresh.reasoning.default.as_ref()) {
            refresh
                .provider
                .accepts_reasoning_effort(effort)
                .map_err(|error| Error::Invalid(error.to_string()))?;
        }
        let withdrawn = chosen.is_some() && retained.is_none();

        let existing = self.settings.dispatcher.clone();
        let prepared = if let Some(dispatcher) = &existing {
            Some(
                dispatcher
                    .prepare_commands(&refresh.commands)
                    .map_err(|error| Error::Other(error.to_string()))?,
            )
        } else {
            None
        };

        let identity = self.identity.clone();
        let settling = identity.settling();
        if self.identity.written() {
            self.emitter.commit(EventPayload::SessionReloaded {
                system_prompt_sha256: prompt_sha256.clone(),
                system_prompt_blob: prompt_blob.clone(),
                plugins: refresh.plugins.clone(),
                api: Some(refresh.api.clone()),
                executor: Some(refresh.executor.clone()),
                reasoning_effort_cleared: withdrawn,
            });
            if let Some(error) = self.emitter.failure() {
                if let (Some(dispatcher), Some(prepared)) = (&existing, prepared) {
                    dispatcher.abort_commands(prepared);
                }
                return Err(store_error(error));
            }
        }

        let mut report = ReloadReport {
            system_prompt_sha256: prompt_sha256.clone(),
            system_prompt_blob: prompt_blob.clone(),
            plugins: refresh.plugins.clone(),
            slash_commands: refresh.slash_commands.clone(),
            prompt_adornments: refresh.prompt_adornments.clone(),
            statuses: refresh.statuses.clone(),
            warnings: std::mem::take(&mut refresh.warnings),
        };
        let confinement = confinement_changes(&self.shell.posture(), &refresh.shell.posture());
        // A prepared first dispatcher is bound and shimmed, but not yet
        // accepting; a failed commit above drops it and removes its socket.
        let fresh = refresh
            .dispatcher
            .take()
            .filter(|_| self.settings.dispatcher.is_none());
        if fresh.is_some() {
            self.settings.dispatcher.clone_from(&fresh);
        }
        let before = self.info();
        // What this reload does to the provider's prompt cache is decided by what
        // it replaces, so it is read before the replacement.
        let mut cache_causes = Vec::new();
        if self.prompt_sha256 != prompt_sha256 {
            cache_causes.push("the system prompt changed".to_owned());
        }
        if (self.settings.reasoning.caching == CacheMode::Markers)
            != (refresh.reasoning.caching == CacheMode::Markers)
        {
            cache_causes.push("the cache markers were turned on or off".to_owned());
        }
        self.prompt = refresh.prompt;
        self.prompt_sha256 = prompt_sha256;
        self.provider = refresh.provider;
        // Adopt the surviving background service only once nothing fallible is
        // left: a failed reload must leave the old shell's service untouched.
        refresh.shell.adopt_background(self.shell.background());
        self.shell = refresh.shell;
        self.hooks.set_ending(false);
        let (removed, added) = self.hooks.replace(&refresh.hooks, &refresh.hook_timeouts);
        self.redaction = refresh.redaction;
        self.hooks.set_redaction(&self.redaction);
        if let Some(dispatcher) = self.settings.dispatcher.as_ref() {
            dispatcher.set_redaction(self.redaction.clone());
        }
        self.context_policy = refresh.context_policy;
        self.settings.plugins = refresh.plugins;
        self.settings.providers = refresh.providers;
        self.settings.hooks = refresh.hooks;
        self.settings.hook_timeouts = refresh.hook_timeouts;
        self.settings.api = refresh.api;
        self.settings.executor = refresh.executor;
        if let Some(report) = refresh.approval {
            self.approvals.set_report(report);
        }
        if withdrawn {
            self.remember_reasoning(&None);
        }
        self.settings.reasoning = refresh.reasoning;
        self.settings.reasoning_effort = retained;
        // The reload can have changed the model or the endpoint behind it.
        self.last_fingerprint = None;
        self.identity.seal(self.identity_records());
        self.sync_reasoning();
        self.publish_aside();
        self.publish_prompt();
        if let Some(on_commit) = refresh.on_commit {
            on_commit();
        }
        // Commands are admitted again only now: one let in earlier would run
        // against the old redaction boundary or hand a child the old wiring.
        if let (Some(dispatcher), Some(prepared)) = (&existing, prepared) {
            dispatcher.apply_commands(prepared);
        } else if let Some(dispatcher) = &fresh {
            if self.owner_questions {
                dispatcher.install_questions(
                    Arc::clone(&self.approvals),
                    Arc::clone(&self.call_clocks),
                    self.ids.clone(),
                );
            }
            dispatcher.activate();
        }
        if let Some(dispatcher) = &self.settings.dispatcher {
            report.warnings.extend(dispatcher.warnings());
        }
        if let Some(effort) = chosen.filter(|_| withdrawn) {
            report.warnings.push(format!(
                "the reasoning effort `{effort}` was cleared: the reloaded model does not \
                 declare it, so the model's configured default applies"
            ));
        }
        report.warnings.extend(confinement);
        if self.settings.reasoning.caching != CacheMode::None
            && let Some(note) = cache_reset_note(&cache_causes)
        {
            report.warnings.push(note);
        }
        drop(settling);
        // Last, with the new wiring all in place. A session that has not started
        // owes nobody an end, and announces whatever it holds when it does.
        if self.announced && !self.ended {
            let mut ending = HookEvent::SessionEnd {
                session: &before,
                reason: EndReason::Completed,
            };
            removed.run_inner_only(&mut ending, None).await;
            for source in self.prompt.sources() {
                let mut payload = self.hook_payload(HookPoint::InstructionsLoaded);
                payload.trigger = Some("reload".to_owned());
                payload.path = Some(source.path.clone());
                payload.contribution = Some(source.contribution.clone());
                payload.kind = Some(source.kind.clone());
                payload.bytes = Some(source.bytes);
                payload.truncated = Some(source.truncated);
                self.hooks
                    .run_payload(
                        HookEvent::Observed { payload: &payload },
                        payload.clone(),
                        None,
                    )
                    .await;
            }
            let info = self.info();
            let mut starting = HookEvent::SessionStart { session: &info };
            added.run_inner_only(&mut starting, None).await;
            let mut payload = self.hook_payload(HookPoint::SessionStart);
            payload.source = Some("reload".to_owned());
            let mut observed = HookEvent::Observed { payload: &payload };
            self.hooks
                .run_configured_only(&mut observed, &payload, None)
                .await;
        }
        Ok(report)
    }

    /// The system prompt, as the model reads it.
    #[must_use]
    pub fn prompt(&self) -> &Prompt {
        &self.prompt
    }

    /// The log's first write failure, if it has had one.
    ///
    /// A turn reports the same failure, but a frontend that already showed a
    /// model error still has to be able to say the record did not land.
    #[must_use]
    pub fn log_failure(&self) -> Option<SinkError> {
        self.emitter.failure()
    }

    /// Take one user message as far as it goes.
    ///
    /// A model failure ends the turn and is returned, because a caller has to
    /// decide what to tell a person; cancellation ends the turn as `Interrupted`
    /// and is not an error. A turn whose record lost an event is an error too,
    /// whatever else it did: the log is the session.
    pub async fn send(&mut self, input: &str, cancel: &CancellationToken) -> Result<Turn> {
        self.send_with(input, Vec::new(), cancel).await
    }

    /// Take one user message with files attached to it.
    ///
    /// Each file is checked and stored before anything is recorded, so a file
    /// that cannot be taken (empty, too large, not an image, a PDF, or a WAV or
    /// MP3 recording, or a kind the model is declared not to accept) refuses the
    /// whole message and leaves the log as it was.
    pub async fn send_with(
        &mut self,
        input: &str,
        attachments: Vec<Attachment>,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        let turn_id = TurnId::from(self.mint("turn"));
        self.send_as_with(turn_id, input, attachments, cancel).await
    }

    /// Take one user message as the turn `turn_id` names.
    ///
    /// The id is the caller's because a surface reports the turn to a person
    /// before it ends, and it is the only thing that lets a later `turn.finished`
    /// be matched to the message it answers.
    pub async fn send_as(
        &mut self,
        turn_id: TurnId,
        input: &str,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        self.send_as_with(turn_id, input, Vec::new(), cancel).await
    }

    /// [`send_as`](Self::send_as) with files attached, as
    /// [`send_with`](Self::send_with) takes them.
    pub async fn send_as_with(
        &mut self,
        turn_id: TurnId,
        input: &str,
        attachments: Vec<Attachment>,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        // Before the turn is open or `session.created` is written: a refusal here
        // must leave nothing behind but a blob no record cites.
        let attachments = self.prepare_attachments(attachments)?;
        self.begin_turn(turn_id, input, attachments, TurnOrigin::User, cancel)
            .await
    }

    /// Take a message the harness composed on its own.
    ///
    /// `trigger` names what activated the harness for a transcript to show; a
    /// developer message that is not a wake leaves it `None`.
    pub async fn send_developer(
        &mut self,
        input: &str,
        trigger: Option<WakeTrigger>,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        let turn_id = TurnId::from(self.mint("turn"));
        self.send_developer_as(turn_id, input, trigger, cancel)
            .await
    }

    /// Take a message the harness sends the model on its own, as the turn
    /// `turn_id` names.
    ///
    /// It is a developer message: the model reads it as part of the
    /// conversation, but it did not come from a person. It runs no
    /// `UserMessage` hooks, takes no attachments, and does not name the session.
    pub(crate) async fn send_developer_as(
        &mut self,
        turn_id: TurnId,
        input: &str,
        trigger: Option<WakeTrigger>,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        self.begin_turn(
            turn_id,
            input,
            Vec::new(),
            TurnOrigin::Developer { trigger },
            cancel,
        )
        .await
    }

    async fn begin_turn(
        &mut self,
        turn_id: TurnId,
        input: &str,
        attachments: Vec<ContentPart>,
        origin: TurnOrigin,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        self.ensure_created();
        // Open from the first moment the turn is running, start hooks included,
        // so an input that arrives while they run is steered rather than queued.
        // The task that drives the session closes it when the turn is over.
        self.steering.open(turn_id.clone());
        self.announce_start().await;
        let outcome = self
            .run_turn(turn_id, input, attachments, origin, cancel)
            .await;
        if let Some(error) = self.emitter.failure() {
            return Err(store_error(error));
        }
        outcome
    }

    /// The shared counter, for a caller that names turns before it runs them.
    #[must_use]
    pub fn ids(&self) -> Ids {
        self.ids.clone()
    }

    /// Commit `session.created`, once, before anything else is recorded.
    ///
    /// A session is a session because it holds a message, not because a process
    /// opened it, so its identity is written when it is first used rather than
    /// when it is opened ([the spec says the same](../spec/tech/agent-loop.md)).
    /// Until then nothing names it on disk: `meta.json` appears with this record,
    /// a listing has no reason to show it, and a resume finds nothing to resume.
    ///
    /// It goes in ahead of the `session.start` hooks, because a hook may commit
    /// and a log whose first record is not its identity is a log no fold can read.
    /// The latch is in `Identity` rather than here because a command can spawn a
    /// child before this session's first turn, and that path reaches the same
    /// record through the handle.
    fn ensure_created(&self) {
        self.identity.ensure_created(&self.emitter);
    }

    /// The record that names this session, for a handle that starts children from it.
    #[must_use]
    pub fn identity(&self) -> Identity {
        self.identity.clone()
    }

    /// Share this session's identity with a handle that can spawn a child from it.
    ///
    /// A handle is built before the session it belongs to, so it holds a pending
    /// identity until it is given this one: a command that spawns a child before
    /// the first turn writes the session's record, and the first turn then finds
    /// it written rather than writing a second.
    pub fn share_identity(&mut self, identity: &Identity) {
        let own = self.identity.clone();
        let _settling = identity.settling();
        identity.seal(self.identity_records());
        // Everything a commit raised from here on sees is settled: either the
        // record it is about to write says this session, or the handle it reads
        // finds the record already in the log.
        if own.written() {
            identity.mark_written();
        }
        self.identity = identity.clone();
    }

    /// The shared cell that names why the running turn was cancelled.
    pub(crate) fn cancel_source(&self) -> Arc<std::sync::atomic::AtomicU8> {
        Arc::clone(&self.cancel_source)
    }

    fn interrupt_source(&self) -> &'static str {
        if self
            .cancel_source
            .load(std::sync::atomic::Ordering::Relaxed)
            == 2
        {
            "session_end"
        } else {
            "turn"
        }
    }

    async fn interrupted(&mut self, turn_id: &TurnId) {
        let mut payload = self.hook_payload(HookPoint::Interrupt);
        payload.turn_id = Some(turn_id.to_string());
        payload.source = Some(self.interrupt_source().to_owned());
        self.observe(payload, None).await;
        self.turn_finished(turn_id, TurnReason::Interrupted, None)
            .await;
    }

    /// Build a configured-handler payload carrying the common fields.
    fn hook_payload(&self, point: HookPoint) -> HookPayload {
        let mut payload = HookPayload::new(point);
        payload.session_id = Some(self.settings.session_id.to_string());
        payload.cwd = Some(self.settings.cwd.clone());
        payload
    }

    /// Run one event with an explicitly built payload so configured handlers see it.
    async fn observe(&self, payload: HookPayload, cancel: Option<&CancellationToken>) -> Verdict {
        self.hooks
            .run_payload(
                HookEvent::Observed { payload: &payload },
                payload.clone(),
                cancel,
            )
            .await
    }

    /// Run the user-message point, with configured handlers seeing edits the
    /// internal hooks made to the input.
    async fn user_message_hooks(
        &self,
        input: &mut String,
        source: &str,
        cancel: &CancellationToken,
    ) -> Verdict {
        let verdict = {
            let mut event = HookEvent::UserMessage { input };
            self.hooks.run_inner_only(&mut event, Some(cancel)).await
        };
        if !matches!(verdict, Verdict::Continue) {
            return verdict;
        }
        let mut payload = self.hook_payload(HookPoint::UserMessage);
        payload.prompt = Some(input.clone());
        payload.source = Some(source.to_owned());
        let mut event = HookEvent::Observed { payload: &payload };
        self.hooks
            .run_configured_only(&mut event, &payload, Some(cancel))
            .await
    }

    /// A `user_message` hook that blocks the prompt keeps its own refusal out of
    /// `stopped_by`, which is for a plugin ending the turn. The warning carries
    /// the reason to the surface so the prompt is not dropped in silence.
    fn warn_blocked_user_message(&self, verdict: &Verdict) {
        let Verdict::Block { plugin, reason } = verdict else {
            return;
        };
        let message = if reason.is_empty() {
            format!("the prompt was blocked by {plugin}")
        } else {
            format!("the prompt was blocked by {plugin}: {reason}")
        };
        self.emitter.commit(EventPayload::Warning {
            code: "user_message_blocked".to_owned(),
            message,
        });
    }

    /// Ask the `session.start` hooks, once, before the first turn.
    ///
    /// The constructors are synchronous and a hook is not, so a session announces
    /// itself when it is first used rather than when it is opened. A session that is
    /// opened and never used never announces itself, and so has nothing to tear
    /// down: the pair stays honest at both ends.
    async fn announce_start(&mut self) {
        if std::mem::replace(&mut self.announced, true) {
            return;
        }
        let report = self.approvals.report();
        if !report.asks {
            let mut payload = self.hook_payload(HookPoint::Headless);
            payload.approval_policy = Some(report.headless.as_str().to_owned());
            payload.depth = Some(self.settings.depth);
            self.hooks
                .run_payload(
                    HookEvent::Observed { payload: &payload },
                    payload.clone(),
                    None,
                )
                .await;
        }
        for source in self.prompt.sources() {
            let mut payload = self.hook_payload(HookPoint::InstructionsLoaded);
            payload.trigger = Some(self.announce_source.to_owned());
            payload.path = Some(source.path.clone());
            payload.contribution = Some(source.contribution.clone());
            payload.kind = Some(source.kind.clone());
            payload.bytes = Some(source.bytes);
            payload.truncated = Some(source.truncated);
            self.hooks
                .run_payload(
                    HookEvent::Observed { payload: &payload },
                    payload.clone(),
                    None,
                )
                .await;
        }
        let info = self.info();
        let mut payload = self.hook_payload(HookPoint::SessionStart);
        payload.source = Some(self.announce_source.to_owned());
        self.hooks
            .run_payload(HookEvent::SessionStart { session: &info }, payload, None)
            .await;
    }

    /// End the session: stop the commands it hosts, ask its `session.end` hooks,
    /// and let go of the writer.
    ///
    /// Only the frontend knows when it is finished with a session and why, so this
    /// is the caller's to do rather than the loop's; a session that is dropped
    /// without it gets no `session.end` hooks, which is what a killed process does
    /// too. A session that never started announces nothing, so no hook tears down
    /// something that was never set up.
    ///
    /// Everything a session has to do on the way out happens here rather than at
    /// any one caller, so a frontend that ends a session by driving one turn and a
    /// driver that ends a child both leave the same record behind.
    pub async fn end(&mut self, reason: EndReason) -> Result<()> {
        // Only an announced session is finished for good: one that is closed
        // before its first turn can still be used afterwards, and its single
        // `session.start`/`session.end` pair must not be spent on a close that
        // never began anything.
        if !self.announced {
            // Nothing announced the session, so no hook pair is spent. Background
            // jobs are not commands a turn started: a plugin may have started one
            // before the first turn, and this close still sweeps them.
            //
            // The trace stays open too. This close is not final -- the session is
            // still usable -- so finishing its span now would take away the parent
            // later turns need, and a waiting export failure must not write its
            // warning before this log's `session.created`.
            //
            // The dispatcher is left running rather than stopped, because it is this
            // session's only one. Stopping it unlinks its socket and refuses
            // admission for good, and the session is still usable -- the pair is
            // unspent, so a later turn announces itself normally -- but every `bash`
            // that turn ran would reach a shim that cannot connect. It is stopped by
            // the close that follows the first turn, and its socket is unlinked when
            // it is dropped.
            return match self.shell.background() {
                Some(background) => background.stop_all().await,
                None => Ok(()),
            };
        }
        if std::mem::replace(&mut self.ended, true) {
            return Ok(());
        }
        // Requests waiting on the owner cannot outlive the session.
        self.approvals.cancel_all_questions();
        // A plugin's session-end hook learns that this is a real close rather
        // than the removal of its hooks during a reload.
        self.hooks.set_ending(true);
        // Before the hooks, because this is the expensive one: a shim outlives the
        // `bash` call that started it, and a command still running is waited for
        // while the writer is still here to record its `command.finished`.
        let stopped = self.stop_commands().await;
        let info = self.info();
        let mut payload = self.hook_payload(HookPoint::SessionEnd);
        payload.reason = Some(reason.as_str().to_owned());
        self.hooks
            .run_payload(
                HookEvent::SessionEnd {
                    session: &info,
                    reason,
                },
                payload,
                None,
            )
            .await;
        // Core's sweep does not depend on the jobs plugin being installed, enabled,
        // reloaded cleanly, or finishing inside its hook timeout.
        let swept = match self.shell.background() {
            Some(background) => background.stop_all().await,
            None => Ok(()),
        };
        self.emitter
            .end_telemetry(
                reason.as_str(),
                matches!(reason, EndReason::Error) || self.emitter.failure().is_some(),
            )
            .await;
        // The session is over, so the writer must not outlive it: a handle on the
        // emitter that a plugin kept would otherwise hold the log's lock, and the
        // session could not be resumed in this process.
        self.emitter.release();
        forget_adopted_background(&self.settings.session_id);
        match (stopped, swept) {
            (Err(first), Err(second)) => Err(Error::Other(format!("{first}; {second}"))),
            (Err(error), _) | (_, Err(error)) => Err(error),
            (Ok(()), Ok(())) => Ok(()),
        }
    }

    /// Stop the plugin commands this session hosts and wait for the ones still
    /// running to record their completion.
    ///
    /// A shim outlives the `bash` call that started it, so an invocation can
    /// still be going when the turn that opened it has finished. [`Session::end`]
    /// calls this while the log is still writable: a `command.finished` written
    /// after the writer is released is rejected, which would leave the log with
    /// an invocation that never ended.
    ///
    /// A command that would not stop is a failure, not a detail: the writer goes
    /// on to be released, so the close reports an invocation that never ended
    /// rather than closing as though the log were whole.
    async fn stop_commands(&self) -> Result<()> {
        match self.settings.dispatcher.as_ref() {
            Some(dispatcher) => dispatcher.shutdown().await,
            None => Ok(()),
        }
    }

    /// Stop the commands a turn that unwound was running.
    ///
    /// A turn that panics -- a provider, or a sink handed the output it forwards --
    /// drops the `bash` future it was awaiting, and dropping a child handle does
    /// not stop the group it started: the group goes on writing to the workspace
    /// while the session says the turn is over. What still names it is the record
    /// the call wrote before it read its first byte, so the records are settled
    /// here, the way a resume settles a servo that was killed, rather than by a
    /// resume that only comes after this session already reported it closed.
    ///
    /// A record that would not settle is not a detail: it is a command that may
    /// still be running, and the warning is what keeps a close from passing for
    /// quiet.
    fn stop_stray_commands(&mut self) {
        let settled = self.shell.reconcile();
        record_reaped(&self.emitter, &settled.reaped, None);
        if !settled.failed.is_empty() {
            self.emitter.commit(EventPayload::Warning {
                code: "commands.left-running".to_owned(),
                message: format!(
                    "a command the turn left running could not be stopped: {}",
                    settled.failed.join("; ")
                ),
            });
        }
    }

    /// Commit a turn's start and remember it as the open turn.
    ///
    /// Opened before the record is made: a sink that records the start and then
    /// unwinds leaves this session holding an open turn, which is what lets the
    /// turn be finished where the unwind is caught rather than read back by the
    /// next resume as an interruption.
    fn turn_started(&mut self, turn_id: &TurnId) {
        self.open = Some(turn_id.clone());
        self.emitter.commit(EventPayload::TurnStarted {
            turn_id: turn_id.clone(),
        });
    }

    /// Commit a turn's ending, whatever the reason it ended for.
    ///
    /// Closed before the record is made: a sink that records the ending and then
    /// unwinds must not leave the turn open, or the unwind that follows would end
    /// a finished turn a second time and say it was an error.
    async fn turn_finished(
        &mut self,
        turn_id: &TurnId,
        reason: TurnReason,
        stopped_by: Option<StoppedBy>,
    ) {
        self.open = None;
        self.emitter.commit(EventPayload::TurnFinished {
            turn_id: turn_id.clone(),
            reason,
            stopped_by: stopped_by.clone(),
        });
        // What a surface asks of an idle session is read from here, so it has to
        // include the turn that just ended.
        self.sync_context();
        let mut payload = self.hook_payload(HookPoint::TurnEnd);
        payload.turn_id = Some(turn_id.to_string());
        payload.reason = Some(
            match reason {
                TurnReason::Completed => "completed",
                TurnReason::Interrupted => "interrupted",
                TurnReason::Error => "error",
                TurnReason::Stopped => "stopped",
            }
            .to_owned(),
        );
        payload.stopped_by =
            stopped_by.and_then(|stopped_by| serde_json::to_value(stopped_by).ok());
        self.observe(payload, None).await;
    }

    /// Finish the turn a panic left open, so the log says how it ended.
    ///
    /// The unwind is caught outside the turn, which is also outside everything
    /// the turn knows: the calls its last reply announced, and which of them have
    /// results. Both are in the transcript. A turn left open is read back by the
    /// next resume as `interrupted` — a person stopping the session and a plugin
    /// panicking would look the same — and its unanswered calls would be repaired
    /// then instead of now, by a process that has to guess what the panic meant.
    pub(crate) async fn abandon_turn(&mut self) {
        // Before the results are synthesized, because they say the call produced
        // nothing: until its group is stopped that is a claim the workspace can
        // contradict.
        self.stop_stray_commands();
        let Some(turn_id) = self.open.take() else {
            return;
        };
        // A reply whose record reached the sink and whose transcript entry did not:
        // the log announces its calls, so they are the ones that need results even
        // though nothing in memory holds them yet.
        let announcing = self.announcing.take();
        let just_announcing = std::mem::take(&mut self.just_announcing);
        let calls = announcing.unwrap_or_else(|| {
            self.transcript
                .iter()
                .rev()
                .find_map(|(_, message)| match message {
                    Message::Assistant { tool_calls, .. } => Some(tool_calls.clone()),
                    _ => None,
                })
                .unwrap_or_default()
        });
        // Both a call that never ran and one that was running when the provider
        // panicked produce nothing the log can vouch for, which is what the
        // synthesized result says.
        self.answer_unrun_calls(&calls, just_announcing);
        self.turn_finished(&turn_id, TurnReason::Error, None).await;
    }

    /// The record of a turn a plugin ended before the model was asked: it started,
    /// and who ended it is on the turn.
    async fn stop_turn(&mut self, turn_id: &TurnId, verdict: &Verdict) -> Turn {
        self.turn_started(turn_id);
        self.finish_stopped(turn_id, verdict).await
    }

    /// Close a turn a plugin ended, naming the plugin on the record and on the turn
    /// the caller is handed: a surface that never reads the log still learns who
    /// stopped it.
    async fn finish_stopped(&mut self, turn_id: &TurnId, verdict: &Verdict) -> Turn {
        let stopped_by = stopped_by(verdict);
        self.turn_finished(turn_id, TurnReason::Stopped, stopped_by.clone())
            .await;
        Turn {
            reason: TurnReason::Stopped,
            stopped_by,
        }
    }

    /// The session as `session.created` recorded it, with this run's prompt and
    /// model: what a hook at either end of the session is shown.
    fn info(&self) -> SessionInfo {
        SessionInfo {
            session_id: self.settings.session_id.clone(),
            cwd: self.settings.cwd.clone(),
            model: self.settings.model.clone(),
            provider: self.settings.provider.clone(),
            api: self.settings.api.clone(),
            executor: self.settings.executor.clone(),
            servo_version: self.settings.servo_version.clone(),
            system_prompt_sha256: self.prompt_sha256.clone(),
            reasoning_effort: self.settings.reasoning_effort.clone(),
        }
    }

    /// Commit `text` as a message from the person and add it to the transcript.
    ///
    /// The one place a person's words enter the log, so the message that opens a
    /// turn and one steered into it are redacted and recorded alike. `steered` says
    /// only which of the two it was: the model reads both the same way. What comes
    /// back is the text as it was recorded, after redaction.
    ///
    /// `attachments` are the stored files that came with it. They go first, ahead
    /// of the text, which is how the model reads them and how an endpoint expects
    /// them; redaction is a text pass and never reads them.
    fn record_user_message(
        &mut self,
        mut text: String,
        attachments: Vec<ContentPart>,
        steered: bool,
    ) -> String {
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut text);
        }
        let msg_id = MsgId::from(self.mint("msg"));
        let mut content = attachments;
        content.push(ContentPart::Text { text: text.clone() });
        self.emitter.commit(EventPayload::UserMessage {
            msg_id: msg_id.clone(),
            content: content.clone(),
            steered,
        });
        if steered {
            self.steered.insert(msg_id.clone());
        }
        self.logged.push(msg_id.clone());
        self.transcript.push((
            msg_id,
            Message::User {
                content,
                name: None,
            },
        ));
        text
    }

    /// Commit `text` as a developer message: words the harness put in the
    /// conversation, such as a settled job's wake-up. Redacted and recorded like
    /// any other message, but not steered and with no attachments of its own.
    fn record_developer_message(
        &mut self,
        mut text: String,
        trigger: Option<WakeTrigger>,
    ) -> String {
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut text);
        }
        let msg_id = MsgId::from(self.mint("msg"));
        self.emitter.commit(EventPayload::DeveloperMessage {
            msg_id: msg_id.clone(),
            content: text.clone(),
            trigger,
        });
        self.logged.push(msg_id.clone());
        self.transcript.push((
            msg_id,
            Message::Developer {
                content: text.clone(),
            },
        ));
        text
    }

    /// Check each attachment, then store it and keep its bytes for the requests
    /// that will cite it.
    ///
    /// All are checked before any is stored: a message with one bad file is
    /// refused whole rather than sent short.
    fn prepare_attachments(&self, attachments: Vec<Attachment>) -> Result<Vec<ContentPart>> {
        if attachments.is_empty() {
            return Ok(Vec::new());
        }
        let mut kinds = Vec::with_capacity(attachments.len());
        for attachment in &attachments {
            let kind = attachment
                .kind()
                .map_err(|error| Error::Invalid(error.to_string()))?;
            if !self.settings.reasoning.accepts(kind.part()) {
                return Err(Error::Invalid(self.settings.reasoning.part_refusal(
                    &self.settings.provider,
                    &self.settings.model,
                    kind.part(),
                )));
            }
            kinds.push(kind);
        }
        let Some(store) = &self.settings.blobs else {
            return Err(Error::Invalid(
                "this session has no blob store, so it cannot keep an attachment".to_owned(),
            ));
        };
        let mut held = self
            .media
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut parts = Vec::with_capacity(kinds.len());
        for (attachment, kind) in attachments.into_iter().zip(kinds) {
            let blob = store.write(attachment.bytes()).map_err(|error| {
                Error::Other(format!(
                    "attachment `{}` could not be stored: {error}",
                    attachment.name()
                ))
            })?;
            parts.push(kind.content_part(blob.clone(), attachment.name()));
            held.insert(blob, attachment.into_bytes());
        }
        Ok(parts)
    }

    /// Put into `request` the note that stands in for each attachment the model
    /// is declared not to take, and say which kinds that was.
    ///
    /// The log keeps the attachment, so a session moved back to a model that takes
    /// it sends it again; only this request goes without. Done to the final
    /// request, so what `messages_blob` records is what was sent.
    fn leave_out_refused_attachments(&self, messages: &mut [Message]) -> BTreeSet<Part> {
        let mut left_out = BTreeSet::new();
        for message in messages {
            let Message::User { content, .. } = message else {
                continue;
            };
            for part in content {
                let Some((kind, _)) = attachment_of(part) else {
                    continue;
                };
                if self.settings.reasoning.accepts(kind) {
                    continue;
                }
                let note = omitted_note(part, &self.settings.model);
                *part = ContentPart::Text { text: note };
                left_out.insert(kind);
            }
        }
        left_out
    }

    /// The bytes behind every attachment `messages` cite.
    ///
    /// Read from the store the first time a resumed session cites one, and checked
    /// against its own name then: a blob that no longer hashes to its reference
    /// must not be sent as though it did.
    fn load_media(&self, messages: &[Message]) -> Result<Media> {
        let mut held = self
            .media
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for message in messages {
            let Message::User { content, .. } = message else {
                continue;
            };
            for part in content {
                let Some((_, blob)) = attachment_of(part) else {
                    continue;
                };
                if held.get(blob).is_some() {
                    continue;
                }
                let store = self.settings.blobs.as_ref().ok_or_else(|| {
                    Error::Other(format!(
                        "attachment {blob} cannot be read back: this session has no blob store"
                    ))
                })?;
                let bytes = store.read(blob).map_err(|error| {
                    Error::Other(format!("attachment {blob} could not be read: {error}"))
                })?;
                if blob.as_str().strip_prefix("sha256:") != Some(sha256_hex(&bytes).as_str()) {
                    return Err(Error::Other(format!(
                        "attachment {blob} does not match its hash; the stored copy was changed"
                    )));
                }
                held.insert(blob.clone(), bytes);
            }
        }
        Ok(held.clone())
    }

    /// Take the input steered into this turn since the last round, one message
    /// each and in the order it arrived.
    ///
    /// Returns the verdict of a `user_message` hook that refused one, which ends
    /// the turn the way it ends one at its start: nothing is committed for the
    /// refused input, and what was left behind it stays in the inbox for the task
    /// that drives the session to queue. Input left alone because the turn was
    /// cancelled is requeued the same way.
    async fn deliver_steering(
        &mut self,
        turn_id: &TurnId,
        cancel: &CancellationToken,
    ) -> Option<Verdict> {
        while !cancel.is_cancelled() {
            let mut text = self.steering.pop()?;
            if self.hooks.has(HookPoint::UserMessage) {
                let typed = text.clone();
                let verdict = self.user_message_hooks(&mut text, "steered", cancel).await;
                // A cancel that landed while the hooks ran leaves the chain
                // answering `Continue` for hooks that never finished, so the input
                // cannot be committed as though they had: it goes back as typed,
                // for the task that drives the session to run as a turn of its own,
                // hooks and all.
                if cancel.is_cancelled() {
                    self.steering.restore(typed);
                    return None;
                }
                if verdict.is_stop() || matches!(verdict, Verdict::Block { .. }) {
                    self.emitter.commit(EventPayload::SteerRefused {
                        turn_id: turn_id.clone(),
                    });
                    self.warn_blocked_user_message(&verdict);
                    return Some(verdict);
                }
            }
            self.record_user_message(text, Vec::new(), true);
        }
        None
    }

    async fn run_turn(
        &mut self,
        turn_id: TurnId,
        input: &str,
        attachments: Vec<ContentPart>,
        origin: TurnOrigin,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        self.last_reply_truncated = false;
        self.last_reply_refused = false;
        self.degrade_noted.store(false, Ordering::Relaxed);
        // A turn can be stopped before it begins. Stopping it before its input is
        // committed is what keeps the log a valid conversation: an input with no
        // reply is one the next request would have to explain, and a plugin that
        // ends a turn has refused to answer rather than answered nothing.
        // A turn cancelled before it starts still records its input, as it did
        // before preparation existed, and asks nothing of the provider.
        let preparation = if cancel.is_cancelled() {
            None
        } else {
            // Resolve anything the provider needs, such as a keychain-backed key,
            // before the input or redaction snapshots are written. The wait runs as
            // an awaited task off the actor so an interrupt still reaches it.
            tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    self.turn_started(&turn_id);
                    self.interrupted(&turn_id).await;
                    return Ok(Turn {
                        reason: TurnReason::Interrupted,
                        stopped_by: None,
                    });
                }
                result = self.provider.prepare() => Some(result),
            }
        };

        let mut text = input.to_owned();
        let origin = match origin {
            TurnOrigin::User => {
                if self.hooks.has(HookPoint::UserMessage) {
                    let verdict = self.user_message_hooks(&mut text, "user", cancel).await;
                    if verdict.is_stop() || matches!(verdict, Verdict::Block { .. }) {
                        self.warn_blocked_user_message(&verdict);
                        return Ok(self.stop_turn(&turn_id, &verdict).await);
                    }
                }
                TurnOrigin::User
            }
            TurnOrigin::Developer { trigger } => TurnOrigin::Developer { trigger },
        };

        // A turn can be stopped before it begins. Stopping it before its input is
        // committed is what keeps the log a valid conversation: an input with no
        // reply is one the next request would have to explain, and a plugin that
        // ends a turn has refused to answer rather than answered nothing.
        if self.hooks.has(HookPoint::TurnStart) {
            let messages = self.messages();
            let verdict = self
                .hooks
                .run(
                    HookEvent::TurnStart {
                        turn: &turn_id,
                        messages: &messages,
                    },
                    Some(cancel),
                )
                .await;
            if verdict.is_stop() {
                return Ok(self.stop_turn(&turn_id, &verdict).await);
            }
        }

        match origin {
            TurnOrigin::User => {
                // A session with no message from a person yet starts its title
                // here, even if a developer turn ran first: a resume or a fork
                // brings a person's history with it and keeps the title it has.
                let first = !self
                    .transcript
                    .iter()
                    .any(|(_, message)| matches!(message, Message::User { .. }));
                let text = self.record_user_message(text, attachments, false);
                if first {
                    self.title_from(&text);
                } else {
                    self.auto_title = false;
                }
            }
            TurnOrigin::Developer { trigger } => {
                self.record_developer_message(text, trigger);
            }
        }

        self.turn_started(&turn_id);
        let Some(preparation) = preparation else {
            self.interrupted(&turn_id).await;
            return Ok(Turn {
                reason: TurnReason::Interrupted,
                stopped_by: None,
            });
        };
        let mut preparation = Some(preparation);
        // True until the turn's first request is built, which is the one that may
        // force a tool call.
        let mut opening = true;

        loop {
            // Before the model is asked again, not after: a log with a hole in it
            // must not be extended with a request built on top of the hole.
            if let Some(error) = self.emitter.failure() {
                return Err(store_error(error));
            }

            // The boundary between rounds: the first request has the opening
            // message to read, and every later one has the results of the calls
            // before it. Steered input lands here and nowhere in between, so a
            // reply's calls are never split by words the model has not seen.
            if let Some(verdict) = self.deliver_steering(&turn_id, cancel).await {
                return Ok(self.finish_stopped(&turn_id, &verdict).await);
            }

            let round = self.round(
                &turn_id,
                cancel,
                preparation.take(),
                std::mem::take(&mut opening),
            );
            let reply = match round.await {
                Round::Reply(reply) => reply,
                Round::Interrupted(reply) => {
                    // A cancelled round that produced nothing is not a reply: the
                    // log records that the model was asked and nothing came back,
                    // not an empty message the transcript would have to carry.
                    let calls = if !reply.text.is_empty() || !reply.calls().is_empty() {
                        self.record_response(reply, true, &turn_id, cancel).await?
                    } else {
                        Vec::new()
                    };
                    // A call that arrived in full but never ran still needs a
                    // result, or the next request would be an invalid conversation.
                    self.answer_unrun_calls(&calls, false);
                    self.interrupted(&turn_id).await;
                    return Ok(Turn {
                        reason: TurnReason::Interrupted,
                        stopped_by: None,
                    });
                }
                Round::Failed {
                    error: redacted,
                    said,
                } => {
                    // The text that did arrive is what the model said, so it is
                    // recorded before the turn fails: a resume showing a turn
                    // that produced nothing would describe a turn that never
                    // happened. The calls do not come with it — a half-written
                    // call cannot be run, and an unrun call needs a result — so
                    // the message records the text and nothing else. A reply that
                    // broke off did not stop, so it does not record `stop`: the
                    // reason it ended with is the failure, and a reader of a
                    // transcript that only has the message still sees it.
                    if !said.text.is_empty() {
                        let text_only = Reply {
                            calls: BTreeMap::new(),
                            finish: Some(FinishReason::new(FinishReason::ERROR)),
                            ..said
                        };
                        self.record_response(text_only, true, &turn_id, cancel)
                            .await?;
                    }
                    // Only an answer from the endpoint replaces what the last one
                    // said: a failure before the request left, or on the wire, is
                    // not the endpoint saying the request fits. Only the structured
                    // code counts; the message's words are never read for it.
                    if redacted.is_context_length() {
                        self.set_rejected_for_length(true);
                    } else if redacted.status().is_some() {
                        self.set_rejected_for_length(false);
                    }
                    self.turn_finished(&turn_id, TurnReason::Error, None).await;
                    return Err(redacted);
                }
                Round::Stopped(verdict) => {
                    // The input is already in the log, so the turn ends with a
                    // reason rather than vanishing: a plugin that caps requests says
                    // so on the turn whose request it refused.
                    return Ok(self.finish_stopped(&turn_id, &verdict).await);
                }
            };

            let finish = finish_of(&reply);
            let served = reply.served.clone();
            // Decided before the reply is committed, because committing it is what
            // makes it the turn's last: from the moment the inbox is shut an input
            // queues instead, and until then one already accepted is read before
            // the turn may end. A reply with calls is never the last.
            let last = reply.calls().is_empty() && self.steering.close_if_empty();
            let calls = self.record_response(reply, false, &turn_id, cancel).await?;

            // A cancel that arrived while the reply was being recorded — a
            // `model.response` hook is where one does — ends the turn here. A reply
            // with no calls has no call for the check below to stop in front of,
            // and finishing it as completed would lose the interrupt.
            if cancel.is_cancelled() {
                self.answer_unrun_calls(&calls, false);
                self.interrupted(&turn_id).await;
                return Ok(Turn {
                    reason: TurnReason::Interrupted,
                    stopped_by: None,
                });
            }

            // Before the branch on calls: a refused, filtered, or oddly ended reply is
            // worth a line whether or not it asked for work, and so is a swapped
            // backend.
            self.note_ending(&finish);
            if let Some(served) = &served {
                self.note_served_model(served);
                self.note_fingerprint(served);
            }

            if calls.is_empty() {
                // Set from every reply with no calls, not only a cut one: a reply
                // that hit the limit can be followed by another in the same turn when
                // steered input arrived, and the answer is the last one.
                self.last_reply_truncated = finish.is_length();
                self.last_reply_refused =
                    finish.is_refusal() || finish.as_str() == CONTENT_FILTER_FINISH;
                if finish.is_length() {
                    self.emitter.commit(EventPayload::Warning {
                        code: "truncated".to_owned(),
                        message: "the reply hit the output token limit".to_owned(),
                    });
                }
                if !last {
                    // Input was steered in while the model answered. The answer is
                    // committed and the turn goes on, so the words are answered
                    // inside the turn they were steered into.
                    continue;
                }
                self.turn_finished(&turn_id, TurnReason::Completed, None)
                    .await;
                return Ok(Turn {
                    reason: TurnReason::Completed,
                    stopped_by: None,
                });
            }

            for call in &calls {
                if cancel.is_cancelled() || self.emitter.failure().is_some() {
                    break;
                }
                self.run_call(call, cancel).await;
            }
            if cancel.is_cancelled() {
                self.answer_unrun_calls(&calls, false);
                self.interrupted(&turn_id).await;
                return Ok(Turn {
                    reason: TurnReason::Interrupted,
                    stopped_by: None,
                });
            }
        }
    }

    /// Says so when a reply ended in a way the loop does nothing else about.
    ///
    /// A refusal arrives as ordinary text with a `refusal` ending, a content
    /// filter or an ending servo has never heard of as a reply that merely
    /// stopped, and without a line in the log all three read as a model that chose
    /// to stop. `stop`, `length` (which has its own warning where the turn
    /// ends), `tool_calls`, and the `error` a broken stream is recorded with are
    /// the endings the loop understands. The reply and its calls are untouched:
    /// this only reports.
    fn note_ending(&self, finish: &FinishReason) {
        let (code, message) = match finish.as_str() {
            FinishReason::STOP
            | FinishReason::LENGTH
            | FinishReason::TOOL_CALLS
            | FinishReason::ERROR => return,
            FinishReason::REFUSAL => ("refusal", "the model declined the request".to_owned()),
            CONTENT_FILTER_FINISH => (
                "content_filter",
                "the endpoint's content filter ended the reply".to_owned(),
            ),
            other => (
                "finish_reason",
                format!("the reply ended with `{other}`, which servo does not know"),
            ),
        };
        self.emitter.commit(EventPayload::Warning {
            code: code.to_owned(),
            message: self.redaction.redact_text(&message),
        });
    }

    /// Names a model the endpoint served that is not the one this request sent.
    ///
    /// A gateway can route a request to another model and an alias answers with a
    /// dated snapshot, and the first is a change the person did not ask for.
    /// [`names_the_same_model`] tells them apart. Each other value is named once
    /// per session so a gateway that always answers with its own alias does not
    /// repeat itself on every reply.
    fn note_served_model(&mut self, served: &servo_agent_sdk::ServedBy) {
        let Some(model) = served.model.as_deref().filter(|model| !model.is_empty()) else {
            return;
        };
        let requested = self.settings.model.as_str();
        if names_the_same_model(requested, model)
            || !self.served_models_noted.insert(model.to_owned())
        {
            return;
        }
        self.emitter.commit(EventPayload::Warning {
            code: "served_model".to_owned(),
            message: self.redaction.redact_text(&format!(
                "the endpoint served `{model}` for the requested `{requested}`"
            )),
        });
    }

    /// Reports a change of backend, which is what ends a cached prefix.
    ///
    /// A `system_fingerprint` that differs from the last one seen means the reply
    /// came from another configuration of the endpoint, and a prompt cache is
    /// kept per backend. A model with no cache has nothing to lose, so it stays
    /// quiet. The newest fingerprint is remembered either way, and a reply that
    /// reports none leaves the remembered one alone: it says nothing about the
    /// backend. A change to a given fingerprint is reported once in a session.
    fn note_fingerprint(&mut self, served: &servo_agent_sdk::ServedBy) {
        let Some(fingerprint) = served
            .system_fingerprint
            .as_deref()
            .filter(|fingerprint| !fingerprint.is_empty())
        else {
            return;
        };
        let previous = self.last_fingerprint.replace(fingerprint.to_owned());
        if let Some(previous) = previous
            && previous != fingerprint
            && self.settings.reasoning.caching != CacheMode::None
            && self.fingerprints_noted.insert(fingerprint.to_owned())
        {
            self.emitter.commit(EventPayload::Warning {
                code: "prompt_cache".to_owned(),
                message: self.redaction.redact_text(&format!(
                    "the endpoint's backend changed (`{previous}` to `{fingerprint}`), so the \
                     cached prefix may not be reused"
                )),
            });
        }
    }

    /// The provider knobs a round sends: the session's own, filled in with the
    /// model's configured request knobs.
    ///
    /// A key the session already set stands, so a knob never replaces `stream` or a
    /// value a caller chose. The knobs sit in `params`, which the encoder already
    /// lets win over the endpoint's `extra_body`, and `model.request` records them,
    /// so a replay needs no config.
    ///
    /// Two knobs depend on what the session does with tools. A request that offers
    /// none leaves out the tool knobs, which an endpoint rejects without tools, and
    /// a session that refuses every call, such as a side question's copy, leaves out
    /// a forced `tool_choice`, which it could never satisfy with an answer.
    ///
    /// A forced `tool_choice` also goes only on the request that opens a turn
    /// (`opening`): forced on every round, no reply could be the turn's last.
    fn request_params(&self, opening: bool) -> serde_json::Map<String, serde_json::Value> {
        let mut params = self.settings.reasoning.request.clone();
        if self.tools_disabled {
            params.remove("tool_choice");
            params.remove("parallel_tool_calls");
        } else if (self.tools_refused || !opening)
            && params
                .get("tool_choice")
                .and_then(serde_json::Value::as_str)
                == Some("required")
        {
            params.remove("tool_choice");
        }
        params.extend(self.settings.params.clone());
        if self.response_format_omitted {
            params.insert("response_format".to_owned(), serde_json::Value::Null);
        }
        params
    }

    /// One model round: encode, send with retries, and fold the stream back into
    /// a reply. The events it commits are the whole record of the attempt.
    async fn round(
        &self,
        turn_id: &TurnId,
        cancel: &CancellationToken,
        preparation: Option<Result<()>>,
        opening: bool,
    ) -> Round {
        if let Some(Err(error)) = preparation {
            let redacted = self.redaction.redact_error(error);
            self.emitter.commit(EventPayload::ModelError {
                req_id: ReqId::from("req_unknown"),
                error_kind: error_kind(&redacted),
                status: redacted.status(),
                message: redacted.to_string(),
            });
            return Round::Failed {
                error: redacted,
                said: Reply::default(),
            };
        }
        let snapshot = self.context_snapshot();
        let mut request = ModelRequest {
            system_prompt: self.prompt.text().to_owned(),
            messages: self.context_policy.view(&snapshot),
            tools: self.request_tools(),
            params: self.request_params(opening),
            reasoning_effort: self.effective_effort().cloned(),
            cache_markers: self.settings.reasoning.caching == CacheMode::Markers,
            media: servo_agent_sdk::Media::default(),
            dialect: self.settings.reasoning.dialect,
        };
        // The ids the request cites are the session's, not the request's: they name
        // the transcript the round was built from, so a hook that changes what is
        // sent changes what the model reads rather than what the log says it read.
        let message_ids = self.logged.clone();
        // Asked once per round rather than per attempt: a hook that describes the
        // request is describing the round, and a retry is the same round sent again.
        if self.hooks.has(HookPoint::ModelRequest) {
            let verdict = self
                .hooks
                .run(
                    HookEvent::ModelRequest {
                        request: &mut request,
                    },
                    Some(cancel),
                )
                .await;
            if verdict.is_stop() {
                return Round::Stopped(verdict);
            }
        }
        // The tool knobs were filled in before the hooks ran. An endpoint rejects
        // them on a request with no tool, so when a hook left none, those still
        // as the profile set them come off. One a hook wrote itself differs and
        // stays. `strict_tools` needs nothing: it only rewrites the tools sent.
        if request.tools.is_empty() {
            request.params.retain(|key, value| {
                !matches!(key.as_str(), "tool_choice" | "parallel_tool_calls")
                    || self.settings.reasoning.request.get(key) != Some(value)
            });
        }
        if let Some(pass) = self.redaction.pass() {
            pass.request(&mut request);
        }
        if let Some(effort) = &request.reasoning_effort
            && let Err(error) = self.accept_effort(effort)
        {
            return Round::Failed {
                error,
                // Nothing was asked of the model, so nothing was said.
                said: Reply::default(),
            };
        }
        // After the hooks and the redaction, so a hook that rewrote the messages is
        // answered for too, and before the request is recorded, so what
        // `messages_blob` holds is what goes out.
        let left_out = self.leave_out_refused_attachments(&mut request.messages);
        if !left_out.is_empty() && !self.degrade_noted.swap(true, Ordering::Relaxed) {
            self.emitter.commit(EventPayload::Warning {
                code: ATTACHMENTS_WARNING.to_owned(),
                message: format!(
                    "{} attachments already in this conversation were left out of the request: \
                     provider `{}` model `{}` {}. They stay in the log and are sent again to a \
                     model that takes them",
                    left_out
                        .iter()
                        .map(|part| part.as_str())
                        .collect::<Vec<_>>()
                        .join(" and "),
                    self.settings.provider,
                    self.settings.model,
                    if self.settings.reasoning.parts_from_catalog {
                        "is listed without audio input in the models.dev catalog, and declaring \
                         capabilities.parts with audio overrides it"
                    } else {
                        "is declared not to accept them"
                    },
                ),
            });
        }
        match self.load_media(&request.messages) {
            Ok(media) => request.media = media,
            Err(error) => {
                return Round::Failed {
                    error,
                    // Nothing was asked of the model, so nothing was said.
                    said: Reply::default(),
                };
            }
        }
        // The record names the hash of the text about to be sent, so a hook that
        // replaced the prompt leaves a hash whose bytes were never written: the
        // session stored the prompt it started with, not this one. A store that
        // cannot take it fails the round rather than cite what cannot be read.
        if request.system_prompt != self.prompt.text()
            && let Some(store) = &self.settings.blobs
            && let Err(error) = store.write(request.system_prompt.as_bytes())
        {
            return Round::Failed {
                error: Error::Other(format!(
                    "the system prompt a hook wrote could not be stored: {error}"
                )),
                // Nothing was asked of the model, so nothing was said.
                said: Reply::default(),
            };
        }
        // A hook may rewrite the messages or the tool list as well, and neither is
        // recoverable from the rest of the record: `message_ids` names the
        // transcript the round was built from, not what a hook left in its place,
        // and an emptied or added tool list is not the built-in schema. What was
        // sent is stored and cited, or the request could never be re-encoded.
        let (messages_blob, tools_blob) = match self.rewritten(&request) {
            Ok(blobs) => blobs,
            Err(error) => {
                return Round::Failed {
                    error,
                    // Nothing was asked of the model, so nothing was said.
                    said: Reply::default(),
                };
            }
        };
        let provider = Arc::clone(&self.provider);
        let stream_redaction = self.redaction.pass();
        let partial: Mutex<Reply> = Mutex::new(Reply::default());
        let last: Mutex<Option<ReqId>> = Mutex::new(None);
        let attempts = AtomicU32::new(0);
        let (emitter, settings) = (&self.emitter, &self.settings);

        let attempt = || {
            let n = attempts.fetch_add(1, Ordering::Relaxed) + 1;
            let req_id = ReqId::from(self.mint("req"));
            *last.lock().expect("the request slot is only locked here") = Some(req_id.clone());
            let request = request.clone();
            let message_ids = message_ids.clone();
            let messages_blob = messages_blob.clone();
            let tools_blob = tools_blob.clone();
            let provider = Arc::clone(&provider);
            let cancel = cancel.clone();
            let stream_redaction = stream_redaction.clone();
            let partial = &partial;
            async move {
                let wire = provider.encode(&request)?;
                // Hashed from what is about to be sent, not from the session's
                // prompt: a `model.request` hook may have rewritten it, and the
                // record has to name the text the model will actually read.
                let system_prompt_sha256 = sha256_hex(request.system_prompt.as_bytes());
                let body_sha256 = sha256_hex(&wire.body);
                emitter.commit(EventPayload::ModelRequest {
                    turn_id: turn_id.clone(),
                    req_id: req_id.clone(),
                    attempt: n,
                    provider: settings.provider.clone(),
                    api: settings.api.clone(),
                    encoder_version: provider.encoder_version(),
                    model: settings.model.clone(),
                    reasoning_effort: request.reasoning_effort.clone(),
                    cache_markers: request.cache_markers,
                    message_ids,
                    messages_blob,
                    tools_blob,
                    params: request.params,
                    system_prompt_sha256,
                    body_sha256,
                    body_len: wire.body.len() as u64,
                    dialect: request.dialect,
                });
                // A request the log could not take must not reach the network:
                // this runs on every attempt, so a retry cannot slip past it.
                if let Some(error) = emitter.failure() {
                    return Err(store_error(error));
                }

                *partial.lock().expect("the reply slot is only locked here") = Reply::default();
                let started = Instant::now();
                let mut thinking: Option<Instant> = None;
                let mut thought_ms = None;
                let mut stream = provider.send(wire, cancel).await?;
                let mut stream_error = None;
                let mut redacted_stream = StreamedReply::default();
                while let Some(delta) = futures::StreamExt::next(&mut stream).await {
                    let delta = match delta {
                        Ok(delta) => delta,
                        Err(error) => {
                            stream_error = Some(error);
                            break;
                        }
                    };
                    // With a redactor active, each field streams through its own
                    // holdback buffer: safe prefixes go out as they arrive, while a
                    // tail that may still complete a secret stays buffered. A later
                    // field waits while an earlier one is still holding bytes so the
                    // live transcript never shows answer text or a tool call ahead
                    // of the reasoning or prose it follows.
                    match &stream_redaction {
                        Some(pass) => {
                            for event in redacted_stream.push(&req_id, &delta, pass) {
                                emitter.transient(event);
                            }
                        }
                        None => {
                            if let Some(event) = delta_event(&req_id, &delta) {
                                emitter.transient(event);
                            }
                        }
                    }
                    // Measured as the window the model spent reasoning, not as the
                    // wait before it started: a surface counting a thought it is
                    // watching and a log reporting one that already passed are the
                    // same clock, and the window is the number a reader wants.
                    match (&thinking, matches!(delta, ModelDelta::Reasoning { .. })) {
                        (None, true) => thinking = Some(Instant::now()),
                        (Some(since), false) if thought_ms.is_none() => {
                            thought_ms = Some(since.elapsed().as_millis() as u64);
                        }
                        _ => {}
                    }
                    let mut shared = partial.lock().expect("the reply slot is only locked here");
                    shared.apply(delta);
                    // The window is closed on the shared reply as soon as it ends,
                    // not copied out of these locals on success alone: a stream that
                    // is interrupted or fails still has a thought that was measured,
                    // and the surface has already drawn it counting.
                    shared.thought_ms = thought_ms;
                }
                if let Some(pass) = &stream_redaction {
                    for event in redacted_stream.finish(&req_id, pass) {
                        emitter.transient(event);
                    }
                    let snapshot = partial
                        .lock()
                        .expect("the reply slot is only locked here")
                        .clone();
                    for event in redacted_tool_call_events(&req_id, &snapshot, pass) {
                        emitter.transient(event);
                    }
                }
                if let Some(error) = stream_error {
                    return Err(error);
                }
                // A reply that streamed nothing but thoughts never left the window,
                // so the window is closed here instead, and on the shared reply as
                // well: a stream that ends without a reason is a failure the caller
                // reports, and it still took the time it took to think.
                let thought_ms =
                    thought_ms.or_else(|| thinking.map(|since| since.elapsed().as_millis() as u64));
                partial
                    .lock()
                    .expect("the reply slot is only locked here")
                    .thought_ms = thought_ms;
                let reply = Reply {
                    req_id: req_id.clone(),
                    latency_ms: started.elapsed().as_millis() as u64,
                    thought_ms,
                    ..partial
                        .lock()
                        .expect("the reply slot is only locked here")
                        .clone()
                };
                if reply.finish.is_none() {
                    return Err(Error::Stream(
                        "the reply ended before saying why it stopped".to_owned(),
                    ));
                }
                Ok(reply)
            }
        };

        let outcome = attempt_with_retry(&self.settings.retry, cancel, attempt, |notice| {
            emitter.commit(EventPayload::ModelRetry {
                req_id: last_req(&last),
                attempt: notice.attempt,
                error_kind: notice.kind(),
                status: notice.status(),
                retry_in_ms: notice.retry_in_ms(),
            });
        })
        .await;

        match outcome {
            Ok(Some(reply)) => Round::Reply(reply),
            Ok(None) => {
                let partial = partial
                    .lock()
                    .expect("the reply slot is only locked here")
                    .clone();
                Round::Interrupted(Reply {
                    req_id: last_req(&last),
                    ..partial
                })
            }
            Err(error) => {
                // Provider errors can echo the key or a URL credential, so they
                // cross the same boundary as model text before being recorded.
                let redacted = self.redaction.redact_error(error);
                emitter.commit(EventPayload::ModelError {
                    req_id: last_req(&last),
                    error_kind: error_kind(&redacted),
                    status: redacted.status(),
                    message: redacted.to_string(),
                });
                // An endpoint that refuses a request carrying a file, for a model
                // nobody said refuses files, is most likely telling us the model
                // cannot read it. Said once, where the person can act on it. A list
                // the catalog narrowed counts as nobody saying: it only rules out
                // audio, which never reaches the request.
                if (self.settings.reasoning.parts.is_none()
                    || self.settings.reasoning.parts_from_catalog)
                    && matches!(redacted.status(), Some(400 | 415 | 422))
                    && request.messages.iter().any(carries_attachment)
                {
                    emitter.commit(EventPayload::Warning {
                        code: ATTACHMENTS_WARNING.to_owned(),
                        message: format!(
                            "the endpoint refused a request that carried an attachment; if \
                             `{}` cannot read images, PDFs, or audio, {PARTS_CAPABILITIES_HINT} so \
                             servo refuses them before sending",
                            self.settings.model
                        ),
                    });
                }
                let said = Reply {
                    req_id: last_req(&last),
                    ..partial
                        .lock()
                        .expect("the reply slot is only locked here")
                        .clone()
                };
                Round::Failed {
                    error: redacted,
                    said,
                }
            }
        }
    }

    /// Record what the model said, writing the parsed reply first.
    ///
    /// An event that cites a blob is only worth committing once the blob exists:
    /// a reference the log cannot resolve is worse than no response at all, so a
    /// store failure ends the turn instead of leaving it dangling.
    async fn record_response(
        &mut self,
        reply: Reply,
        interrupted: bool,
        turn_id: &TurnId,
        cancel: &CancellationToken,
    ) -> Result<Vec<ToolCall>> {
        // Redact before anything about the reply is written or shown: the parsed
        // reply blob, the event, the transcript, and the hooks all see the same
        // scrubbed reply, while the calls handed back to run keep their original
        // arguments so a command that needs a credential can still use it.
        let mut reply = reply;
        let original_calls = reply.calls();
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut reply.text);
            pass.text(&mut reply.reasoning);
            pass.details(&mut reply.reasoning_details);
            // Who served it and why it ended are the endpoint's own strings too.
            if let Some(served) = &mut reply.served {
                pass.optional(&mut served.model);
                pass.optional(&mut served.system_fingerprint);
                pass.optional(&mut served.service_tier);
            }
            if let Some(finish) = &mut reply.finish {
                let mut ending = finish.as_str().to_owned();
                if pass.text(&mut ending) {
                    *finish = FinishReason::new(ending);
                }
            }
            for call in reply.calls.values_mut() {
                pass.optional(&mut call.name);
                pass.arguments(&mut call.arguments);
            }
        }
        let finish = finish_of(&reply);
        let blob = match self.parsed_reply_blob_for(&reply, &finish) {
            Ok(blob) => blob,
            Err(error) => {
                self.turn_finished(turn_id, TurnReason::Error, None).await;
                return Err(error);
            }
        };
        let calls = reply.calls();
        if self.hooks.has(HookPoint::ModelResponse) {
            // Read-only: the reply is what the model said, so a hook may watch it
            // and may not edit the transcript's account of it.
            let seen = ModelReply {
                text: reply.text.clone(),
                tool_calls: calls.clone(),
                finish_reason: finish.clone(),
                usage: reply.usage,
            };
            self.hooks
                .run(HookEvent::ModelResponse { reply: &seen }, Some(cancel))
                .await;
        }
        // After the hooks, so the one that reports the failure this reply
        // recovers from still reads it.
        if self.rejected_for_length {
            self.set_rejected_for_length(false);
        }
        let msg_id = MsgId::from(self.mint("msg"));
        self.logged.push(msg_id.clone());
        // Set before the commit and cleared once the transcript holds the reply:
        // the sink the commit hands the event to can panic, and a log that names
        // these calls with no transcript behind them is what `abandon_turn` has to
        // answer for.
        self.announcing = Some(calls.clone());
        self.just_announcing = true;
        self.emitter.commit(EventPayload::ModelResponse {
            req_id: reply.req_id,
            msg_id: msg_id.clone(),
            reasoning: (!reply.reasoning.is_empty()).then(|| reply.reasoning.clone()),
            reasoning_details: reply.reasoning_details.clone(),
            served: reply.served,
            text: reply.text.clone(),
            tool_calls: calls.clone(),
            finish_reason: finish,
            usage: reply.usage,
            latency_ms: reply.latency_ms,
            thought_ms: reply.thought_ms,
            raw_blob: blob,
            interrupted,
            reasoning_field: reply.reasoning_field,
        });
        // A reply that reports no usage (zero, or an interrupted one) says nothing
        // about the context's size, so the last reading stands.
        if reply.usage.input_tokens > 0 {
            self.last_input_tokens = Some(reply.usage.input_tokens);
        }
        self.transcript.push((
            msg_id,
            Message::Assistant {
                content: reply.text,
                tool_calls: calls.clone(),
                reasoning: (!reply.reasoning.is_empty()).then_some(reply.reasoning),
                reasoning_details: reply.reasoning_details,
                name: None,
                reasoning_field: reply.reasoning_field,
            },
        ));
        self.announcing = None;
        self.just_announcing = false;
        Ok(original_calls)
    }

    /// The blobs a rewritten request's message list and tool list are stored in,
    /// when a `ModelRequest` hook changed either.
    ///
    /// Absent from the pair means the request carries what the log already has:
    /// the transcript `message_ids` names, and the built-in `bash` schema. A
    /// store that cannot take a rewritten list fails the round, for the same
    /// reason a rewritten prompt does: a record must never cite bytes that were
    /// never written. A session with no blob store keeps no copy and cites none,
    /// which is the shape every in-process test session has, and a replay of such
    /// a record reports the bytes it cannot reproduce rather than inventing them.
    fn rewritten(&self, request: &ModelRequest) -> Result<(Option<BlobRef>, Option<BlobRef>)> {
        let Some(store) = &self.settings.blobs else {
            return Ok((None, None));
        };
        // Comparing unconditionally also covers a request the host redacted at
        // its own boundary without a hook: what was sent is stored and cited, or
        // the request could never be re-encoded on replay.
        let mut messages = None;
        if request.messages != self.messages() {
            let bytes = listed(&request.messages, "messages")?;
            messages = Some(store.write(&bytes).map_err(|error| {
                Error::Other(format!(
                    "the messages a hook wrote could not be stored: {error}"
                ))
            })?);
        }
        let mut tools = None;
        if request.tools != ToolDefinition::bash() {
            let bytes = listed(&request.tools, "tools")?;
            tools = Some(store.write(&bytes).map_err(|error| {
                Error::Other(format!(
                    "the tools a hook wrote could not be stored: {error}"
                ))
            })?);
        }
        Ok((messages, tools))
    }

    /// Resolve the parsed reply into the reference the log stores: written
    /// through the configured store when there is one, hashed in place otherwise.
    fn parsed_reply_blob_for(&self, reply: &Reply, finish: &FinishReason) -> Result<BlobRef> {
        let parsed = crate::response::ParsedReply {
            text: reply.text.clone(),
            reasoning: (!reply.reasoning.is_empty()).then(|| reply.reasoning.clone()),
            reasoning_details: reply.reasoning_details.clone(),
            tool_calls: reply.calls(),
            finish_reason: Some(finish.clone()),
            usage: reply.usage,
            reasoning_field: reply.reasoning_field,
        };
        let bytes = parsed.to_bytes();
        match &self.settings.blobs {
            Some(store) => store.write(&bytes).map_err(|error| {
                Error::Other(format!("the model reply could not be stored: {error}"))
            }),
            None => Ok(blob_ref(&sha256_hex(&bytes))),
        }
    }

    /// Run one `bash` call and commit its record. A call whose arguments will not
    /// parse still gets exactly one result: the parse failure, verbatim.
    async fn run_call(&mut self, call: &ToolCall, cancel: &CancellationToken) {
        // A command this call runs reads the context from here, and the reply that
        // made the call is in the transcript by now.
        self.sync_context();
        // A session that was offered no tool answers a call it makes anyway with a
        // refusal, the way it answers one it cannot parse: nothing runs. One that
        // was offered the tool and told to refuse it says the same.
        let parsed = if self.tools_disabled || self.tools_refused {
            Err("tools are disabled in this session; reply in text".to_owned())
        } else {
            serde_json::from_str::<BashArgs>(&call.arguments_raw)
                .map_err(|error| format!("invalid arguments: {error}"))
                .and_then(described)
        };
        let args = match parsed {
            Ok(args) => args,
            Err(note) => {
                let mut note = note;
                if let Some(pass) = self.redaction.pass() {
                    pass.text(&mut note);
                }
                // The model's copy goes through the same rule a command's output
                // does, because a resumed transcript is built by folding what was
                // recorded: a note kept verbatim here and stripped there would
                // make the next replayed request disagree with the bytes sent.
                let content = tool_result_text(None, None, false, false, 0, &note);
                self.finish_tool(
                    &call.call_id,
                    EventPayload::ToolFinished {
                        call_id: call.call_id.clone(),
                        exit_code: None,
                        signal: None,
                        timed_out: false,
                        interrupted: false,
                        shell_reset: false,
                        cwd: None,
                        duration_ms: 0,
                        output_inline: note.clone(),
                        output_path: None,
                        output_bytes: note.len() as u64,
                        output_lines: 1,
                        binary: false,
                    },
                    content,
                );
                return;
            }
        };

        // The id is the reply's, not the hook's: recording a call under an id the
        // assistant message never used would leave the next request pairing a result
        // with nothing, so a hook that rewrites this one is ignored.
        let call_id = call.call_id.clone();
        let mut call = BashCall {
            args,
            call_id: call_id.clone(),
        };
        let tool_before = if self.hooks.has(HookPoint::ToolBefore) {
            let verdict = {
                let mut event = HookEvent::ToolBefore { call: &mut call };
                self.hooks.run_inner_only(&mut event, Some(cancel)).await
            };
            if matches!(verdict, Verdict::Continue) {
                let mut payload = self.hook_payload(HookPoint::ToolBefore);
                payload.call_id = Some(call.call_id.to_string());
                payload.tool_name = Some("bash".to_owned());
                payload.tool_input = serde_json::to_value(&call.args).ok();
                let mut event = HookEvent::Observed { payload: &payload };
                self.hooks
                    .run_configured_only(&mut event, &payload, Some(cancel))
                    .await
            } else {
                verdict
            }
        } else {
            Verdict::Continue
        };
        if let Verdict::Deny { plugin, reason } | Verdict::Block { plugin, reason } = tool_before {
            let mut plugin = plugin;
            let mut reason = reason;
            if let Some(pass) = self.redaction.pass() {
                pass.text(&mut plugin);
                pass.text(&mut reason);
            }
            // A refused call never ran, so it gets no `tool.started`: what it
            // would have run is in the reply that asked for it, and the model is
            // told who refused and why.
            let note = format!("denied by {plugin}: {reason}");
            self.finish_tool(
                &call_id,
                EventPayload::ToolVetoed {
                    call_id: call_id.clone(),
                    plugin,
                    reason,
                },
                note,
            );
            return;
        }
        // The hooks and the shell see the executable arguments; only the
        // recorded copy goes through redaction, so a command that needs a
        // credential can still use it while the log keeps the scrubbed text.
        let args = call.args;
        let mut recorded = args.clone();
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut recorded.description);
            pass.text(&mut recorded.command);
        }

        // A turn can be interrupted while a hook has the call, and the shell runs
        // what it is given even with a token that is already cancelled. The hooks
        // are the last thing before it, so the token is read again here: the call
        // is answered as interrupted, the way one the loop skipped is.
        if cancel.is_cancelled() {
            return;
        }

        self.emitter.commit(EventPayload::ToolStarted {
            call_id: call_id.clone(),
            description: recorded.description,
            command: recorded.command,
            timeout_s: self.shell.applied_timeout_s(args.timeout),
            shell: None,
        });
        // No command runs without its start in the log: the turn stops here and
        // recovery closes the call the next time the session is opened.
        if self.emitter.failure().is_some() {
            return;
        }

        // A plugin command invoked from inside this call is recorded against it.
        // The scope clears on every way out of the call, including the ones that
        // never reach an exit code.
        let _scope = self
            .settings
            .dispatcher
            .as_ref()
            .map(|dispatcher| CallScope::for_model(Arc::clone(dispatcher), &call_id, cancel));
        let clock = self.call_clocks.register(&call_id);
        let _cleanup = QuestionCleanup {
            owner: Arc::clone(&self.approvals),
            call_id: call_id.clone(),
        };

        // What the command writes goes to a frontend as it arrives. It is a
        // broadcast, never a log record: the log keeps the call's whole output in
        // its `tool.finished`, and a second copy per piece would be the same text
        // written twice.
        let tap = LiveTap {
            emitter: &self.emitter,
            call_id: call_id.clone(),
        };
        let call = ShellCall {
            call_id: call_id.as_str(),
            command: &args.command,
            dir: args.dir.as_deref(),
            timeout_s: args.timeout,
            grant: None,
        };
        let mut outcome = self
            .shell
            .run_with_clock(call, cancel, Some(&tap), Some(clock.clock()))
            .await;
        let mut note = None;
        if let Ok(refused) = &outcome
            && !refused.denials.is_empty()
            && !cancel.is_cancelled()
        {
            let refused = refused.clone();
            let escalated = self
                .escalate(call, refused, cancel, &tap, Some(clock.clock()))
                .await;
            outcome = escalated.outcome;
            note = Some(escalated.note);
        }

        let (payload, content) = match outcome {
            Ok(outcome) => self.ran(&call_id, outcome, note.as_deref(), cancel).await,
            Err(error) => {
                let mut note = error.to_string();
                if let Some(pass) = self.redaction.pass() {
                    pass.text(&mut note);
                }
                let payload = EventPayload::ToolFinished {
                    call_id: call_id.clone(),
                    exit_code: None,
                    signal: None,
                    timed_out: false,
                    interrupted: false,
                    shell_reset: false,
                    cwd: None,
                    duration_ms: 0,
                    output_inline: note.clone(),
                    output_path: None,
                    output_bytes: note.len() as u64,
                    output_lines: 1,
                    binary: false,
                };
                // A shell error carries the path or command the shell refused, and
                // a path can hold a carriage return or an escape sequence: the log
                // keeps the note as it was made and the model's copy is stripped,
                // which is what a fold of that record builds on a resume.
                let content = tool_result_text(None, None, false, false, 0, &note);
                (payload, content)
            }
        };
        self.finish_tool(&call_id, payload, content);
    }

    /// The record of a command that ran, and the text the model reads for it.
    ///
    /// The record is built from the output as the `ToolAfter` hooks left it: a hook
    /// that rewrote the text changes both what the model reads and what the log
    /// says it was told, or the two would disagree the moment it was resumed.
    async fn ran(
        &self,
        call_id: &CallId,
        outcome: Outcome,
        note: Option<&str>,
        cancel: &CancellationToken,
    ) -> (EventPayload, String) {
        let mut output = self.after_hooks(call_id, &outcome, cancel).await;
        self.keep_output(&mut output, note);
        if self.hooks.has(HookPoint::ToolAfter) {
            let mut payload = self.hook_payload(HookPoint::ToolAfter);
            payload.call_id = Some(call_id.to_string());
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
            let mut event = HookEvent::Observed { payload: &payload };
            self.hooks
                .run_configured_only(&mut event, &payload, Some(cancel))
                .await;
        }
        let content = tool_result_text(
            output.exit_code,
            output.signal,
            output.timed_out,
            output.interrupted,
            output.duration_ms,
            &output.text,
        );
        let payload = EventPayload::ToolFinished {
            call_id: call_id.clone(),
            exit_code: output.exit_code,
            signal: output.signal,
            timed_out: output.timed_out,
            interrupted: output.interrupted,
            shell_reset: false,
            cwd: Some(outcome.cwd.display().to_string()),
            duration_ms: output.duration_ms,
            output_inline: output.text.clone(),
            output_path: output
                .output_path
                .as_ref()
                .map(|path| path.display().to_string()),
            output_bytes: output.output_bytes,
            output_lines: output.output_lines,
            binary: output.binary,
        };
        (payload, content)
    }

    /// Put the sandbox's note ahead of a command's output, and redact it.
    ///
    /// The note goes first and before redaction, which covers it too. The byte and
    /// line counts stay the command's own. Mandatory host redaction runs after the
    /// hooks and independently of turn cancellation: a cancelled turn skips
    /// `ToolAfter`, but the command's output is still committed and read.
    fn keep_output(&self, output: &mut BashOutput, note: Option<&str>) {
        if let Some(note) = note {
            output.text = format!("{note}\n{}", output.text);
        }
        if let Some(pass) = self.redaction.pass() {
            let mut text = output.text.clone();
            if pass.text(&mut text) {
                output.set_text(text);
            }
        }
    }

    /// The finished command as a `ToolAfter` hook sees it, after every hook has
    /// had its say. The shell's own report is the starting point; nothing a hook
    /// does can change what the command actually exited with.
    async fn after_hooks(
        &self,
        call_id: &CallId,
        outcome: &Outcome,
        cancel: &CancellationToken,
    ) -> BashOutput {
        let mut output = hook_output(call_id, outcome);
        if self.hooks.has(HookPoint::ToolAfter) {
            let mut event = HookEvent::ToolAfter {
                output: &mut output,
            };
            self.hooks.run_inner_only(&mut event, Some(cancel)).await;
        }
        output
    }

    ///
    /// The transcript takes the result before the record is made: a sink that
    /// records it and then unwinds would otherwise leave the log with a result
    /// the transcript never took, and the abandonment would synthesize a second
    /// one for the same call.
    fn finish_tool(&mut self, call_id: &CallId, payload: EventPayload, content: String) {
        self.transcript.push((
            MsgId::from(self.mint("msg")),
            Message::Tool {
                tool_call_id: call_id.clone(),
                content,
            },
        ));
        self.emitter.commit(payload);
    }

    /// The turn was cancelled before every call ran: each call the assistant
    /// announced that never ran gets a synthesized result, so the transcript stays
    /// a valid conversation and the reply keeps the calls it has results for.
    ///
    /// Results pair by occurrence, not by id: a provider may reuse a call id
    /// within one turn, so one stored result answers one call, and a second call
    /// with the same id still needs its own.
    ///
    /// `whole_reply` says the calls are a reply the transcript does not hold yet,
    /// so none of the results it does hold can answer them.
    fn answer_unrun_calls(&mut self, calls: &[ToolCall], whole_reply: bool) {
        let mut answered = if whole_reply {
            Vec::new()
        } else {
            self.results_after_current_reply()
        };
        let mut unrun: Vec<&CallId> = Vec::new();
        for call in calls {
            match answered
                .iter()
                .position(|answered| **answered == call.call_id)
            {
                Some(index) => {
                    answered.remove(index);
                }
                None => unrun.push(&call.call_id),
            }
        }
        for call_id in unrun {
            let content = tool_result_text(None, None, false, true, 0, "");
            self.finish_tool(
                call_id,
                EventPayload::ToolFinished {
                    call_id: call_id.clone(),
                    exit_code: None,
                    signal: None,
                    timed_out: false,
                    interrupted: true,
                    shell_reset: false,
                    cwd: None,
                    duration_ms: 0,
                    output_inline: String::new(),
                    output_path: None,
                    output_bytes: 0,
                    output_lines: 0,
                    binary: false,
                },
                content,
            );
        }
    }

    /// The results that may answer the current reply's calls, taken only from the
    /// part of the transcript that follows it.
    ///
    /// The reply is appended before its calls run, so the last assistant message
    /// is the one being answered and every tool result before it belongs to an
    /// earlier reply. A provider may reuse a call id between replies, so a result
    /// from before the current reply must not count against it: it already
    /// answered the call it was written for, and counting it would leave the
    /// current call unanswered in a turn that is finished. With no reply in the
    /// transcript there is nothing to scope to, so the whole of it is used.
    fn results_after_current_reply(&self) -> Vec<&CallId> {
        let start = self
            .transcript
            .iter()
            .rposition(|(_, message)| matches!(message, Message::Assistant { .. }))
            .map_or(0, |index| index + 1);
        self.transcript[start..]
            .iter()
            .filter_map(|(_, message)| match message {
                Message::Tool { tool_call_id, .. } => Some(tool_call_id),
                _ => None,
            })
            .collect()
    }

    fn mint(&self, prefix: &str) -> String {
        self.ids.next(prefix)
    }
}

/// The bytes a blob of a rewritten message list or tool list holds: the
/// canonical JSON of the list, which `servo session inspect request` reads back
/// into the same `Message` or `ToolDefinition` values.
fn listed<T: serde::Serialize + ?Sized>(items: &T, what: &str) -> Result<Vec<u8>> {
    serde_json::to_vec(items).map_err(|error| {
        Error::Invalid(format!(
            "the {what} a hook wrote are not serializable: {error}"
        ))
    })
}

/// `sha256:<hex>`, the blob reference shape the log stores.
pub(crate) fn blob_ref(hash: &Sha256Hex) -> BlobRef {
    BlobRef::new(format!("sha256:{hash}"))
}

/// The sentence that says a provider's prompt cache starts cold, from the causes
/// found, or nothing when there are none.
fn cache_reset_note(causes: &[String]) -> Option<String> {
    (!causes.is_empty()).then(|| {
        format!(
            "{}, so the provider's prompt cache is invalidated in full and the next request \
             is a cache miss",
            causes.join(" and ")
        )
    })
}

/// Why a resumed session's first request cannot read the cache its last one wrote.
///
/// Both are compared with what the log says the last request was built from: the
/// prompt hash the session last recorded (not the request's own, which a hook may
/// have rewritten), and the encoder version of the last `model.request` for the
/// same api. A log with no request has cached nothing, so it has nothing to lose.
fn resume_cache_causes(
    events: &[servo_agent_sdk::Event],
    recorded: Option<&servo_agent_sdk::SessionInfo>,
    prompt_sha256: &Sha256Hex,
    api: &str,
    encoder_version: Option<u32>,
) -> Vec<String> {
    let last_request = events.iter().rev().find_map(|event| match &event.payload {
        EventPayload::ModelRequest {
            api,
            encoder_version,
            ..
        } => Some((api.as_str(), *encoder_version)),
        _ => None,
    });
    let Some((last_api, last_version)) = last_request else {
        return Vec::new();
    };
    let mut causes = Vec::new();
    if recorded.is_some_and(|info| &info.system_prompt_sha256 != prompt_sha256) {
        causes.push(
            "the system prompt differs from the one the last request sent, as a new day, a \
             plugin, or a config change makes it"
                .to_owned(),
        );
    }
    if let (Some(encoder_version), true) = (encoder_version, last_api == api)
        && last_version != encoder_version
    {
        causes.push(format!(
            "the encoder is version {encoder_version}, not the {last_version} that wrote the \
             last request"
        ));
    }
    causes
}

/// What `session.created` says about a session.
///
/// Built from the settings rather than from the session, so the handle a command
/// spawns through can write it before the session's first turn.
/// The explicit efforts a session log remembers for each provider/model.
fn reasoning_memory(events: &[servo_agent_sdk::Event]) -> BTreeMap<ModelKey, ReasoningEffort> {
    let mut memory = BTreeMap::new();
    let mut current: Option<ModelKey> = None;
    for event in events {
        match &event.payload {
            EventPayload::SessionCreated {
                provider,
                model,
                reasoning_effort,
                ..
            } => {
                let key = (provider.clone(), model.clone());
                if let Some(effort) = reasoning_effort {
                    memory.insert(key.clone(), effort.clone());
                }
                current = Some(key);
            }
            EventPayload::SessionResumed {
                provider,
                model,
                reasoning_effort,
                ..
            } => {
                let (mut current_provider, mut current_model) = current.clone().unwrap_or_default();
                if let Some(provider) = provider {
                    current_provider.clone_from(provider);
                }
                if let Some(model) = model {
                    current_model.clone_from(model);
                }
                let key = (current_provider, current_model);
                if let Some(effort) = reasoning_effort {
                    memory.insert(key.clone(), effort.clone());
                }
                current = Some(key);
            }
            EventPayload::ModelChanged {
                provider, model, ..
            } => {
                current = Some((provider.clone(), model.clone()));
            }
            EventPayload::SessionReloaded {
                reasoning_effort_cleared: true,
                ..
            } => {
                if let Some(key) = &current {
                    memory.remove(key);
                }
            }
            EventPayload::ReasoningChanged { reasoning_effort } => {
                if let Some(key) = current.clone() {
                    match reasoning_effort {
                        Some(effort) => {
                            memory.insert(key, effort.clone());
                        }
                        None => {
                            memory.remove(&key);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    memory
}

pub(crate) fn identity_of(settings: &SessionSettings, prompt_sha256: &Sha256Hex) -> EventPayload {
    EventPayload::SessionCreated {
        schema_version: SCHEMA_VERSION,
        session_id: settings.session_id.clone(),
        parent_id: settings.parent_id.clone(),
        depth: settings.depth,
        cwd: settings.cwd.clone(),
        model: settings.model.clone(),
        provider: settings.provider.clone(),
        api: settings.api.clone(),
        executor: settings.executor.clone(),
        servo_version: settings.servo_version.clone(),
        plugins: settings.plugins.clone(),
        system_prompt_sha256: prompt_sha256.clone(),
        system_prompt_blob: blob_ref(prompt_sha256),
        reasoning_effort: settings.reasoning_effort.clone(),
        forked_from: None,
    }
}

/// Why an effort the model does not declare was refused.
fn unsupported_effort_message(
    provider: &str,
    model: &str,
    effort: &ReasoningEffort,
    profile: &ReasoningProfile,
) -> String {
    profile.refusal(provider, model, effort)
}

/// A call's arguments, refused unless it said what it is doing.
///
/// `description` is the schema's first requirement, so a call that omits the key
/// never parses. The key is not the requirement, though: `""` and `"   "` parse,
/// and a block headlined with a blank line is the same missing label with a
/// different cause. The schema says the person reads this instead of the command,
/// so a call without one is refused here, where it is still the model's to fix,
/// rather than run under a label nobody wrote.
fn described(args: BashArgs) -> std::result::Result<BashArgs, String> {
    match args.description.trim().is_empty() {
        true => Err(
            "invalid arguments: `description` is required and was empty; say what the \
                    command does in one plain sentence and call again"
                .to_owned(),
        ),
        false => Ok(args),
    }
}

/// The session's hooks, bound to the session they run in.
///
/// The chain is built once, before the first hook can run, so a point that is never
/// reached costs nothing and the per-plugin state a hook keeps is the session's own.
fn chain_for(settings: &SessionSettings, emitter: Emitter) -> HookChain {
    let chain = HookChain::new(
        &settings.hooks,
        &settings.hook_timeouts,
        settings.session_id.clone(),
        PathBuf::from(&settings.cwd),
        emitter,
    );
    chain.set_model(&settings.provider, &settings.model);
    chain.set_context_window(settings.reasoning.context_window);
    chain.set_session_dir(settings.session_dir.clone());
    chain
}

/// How a finished command reaches the `ToolAfter` hooks, before any of them has
/// had its say.
///
/// `truncated` is the shell's own verdict, not whether the full output reached a
/// file: `Shell::save` returns `None` when no output directory is configured and
/// leaves the path empty when a spill fails, and both still hand the hooks a
/// shortened view. `BashOutput::set_text` keeps the command's byte and line totals
/// whenever the output is truncated, so a flag read off `output_path` would let a
/// hook's rewrite overwrite what the command really wrote.
fn hook_output(call_id: &CallId, outcome: &Outcome) -> BashOutput {
    BashOutput {
        call_id: call_id.clone(),
        exit_code: outcome.status.code,
        signal: outcome.status.signal,
        timed_out: outcome.stopped == Some(Stop::Timeout),
        interrupted: outcome.stopped == Some(Stop::Cancelled),
        duration_ms: outcome.duration.as_millis() as u64,
        text: outcome.output.clone(),
        truncated: outcome.truncation.is_some(),
        output_path: outcome.output_path.clone(),
        output_bytes: outcome.output_bytes,
        output_lines: outcome.output_lines,
        binary: outcome.binary,
    }
}

/// Report what background reconciliation found in the guard directory.
fn report_background(emitter: &Emitter, background: &BackgroundReconciliation) {
    record_reaped(emitter, &background.reaped, None);
    if !background.unverified.is_empty() || !background.failed.is_empty() {
        let mut parts: Vec<String> = background
            .unverified
            .iter()
            .map(|item| format!("job {} could not be verified: {}", item.id, item.reason))
            .collect();
        parts.extend(
            background
                .failed
                .iter()
                .map(|failure| format!("background guard could not be read: {failure}")),
        );
        emitter.commit(EventPayload::Warning {
            code: "background_jobs".to_owned(),
            message: parts.join("; "),
        });
    }
}

/// Commit what became of the groups a set of records named.
///
/// Both a resume and a turn that unwound settle records, and both owe the log the
/// same verdicts: a `Gone` record names no process, so it has nothing to say and
/// is dropped here rather than committed as a verdict about nothing.
///
/// `session` is the descendant the groups belonged to, or `None` for the session's
/// own.
fn record_reaped(emitter: &Emitter, reaped: &[Reaped], session: Option<&SessionId>) {
    for reaped in reaped {
        let (pid, outcome, reason) = match reaped {
            Reaped::Stopped { pid } => (*pid, ReapOutcome::Stopped, None),
            Reaped::Unverified { pid, reason } => {
                (*pid, ReapOutcome::Unverified, Some(reason.clone()))
            }
            Reaped::Gone => continue,
        };
        emitter.commit(EventPayload::CommandReaped {
            pid,
            outcome,
            reason,
            session_id: session.cloned(),
        });
    }
}

/// Commit what every session below the resumed one left running, each against its
/// own id, a session before the ones it started.
fn record_descendants(emitter: &Emitter, descendants: &[crate::recover::Descendant]) {
    for descendant in descendants {
        record_reaped(emitter, &descendant.reaped, Some(&descendant.id));
        record_descendants(emitter, &descendant.children);
    }
}

/// Close the turn the log's last process left open, and continue its numbering.
///
/// What a resume of the session itself and the repair of a session below it have
/// in common: the same events a live interrupt would have committed, numbered on
/// from the log, so that a reader cannot tell which of them closed it.
fn repair(
    emitter: &Emitter,
    log: &crate::recover::StoredLog,
    leftover: Option<crate::recover::Leftover>,
    descendants: &[crate::recover::Descendant],
) -> crate::recover::Recovery {
    let recovery = crate::recover::recovery_with(&log.events, leftover, descendants);
    emitter.adopt_seq(recovery.last_seq);
    emitter.adopt_history(&log.events);
    for payload in recovery.repair.iter().cloned() {
        emitter.commit(payload);
    }
    recovery
}

impl crate::recover::Descendant {
    /// Close the turn a killed servo left open in this session's log, and record
    /// what it left running.
    ///
    /// The log is the one a resume of a session above this one found and repaired
    /// on its behalf: the session is not resumed, so it gets no `session.resumed`
    /// and nothing of its own is rebuilt, only what the kill left unfinished is
    /// closed. What was found below it feeds the note on the call that was running,
    /// and what it left running is recorded without a session id, since it is its
    /// own. What its children left is recorded by the resumed session, once.
    ///
    /// A commit that fails latches on `emitter`, and the caller decides what that
    /// means for the files that remember what was found.
    pub fn settle(&self, log: &crate::recover::StoredLog, emitter: &Emitter) {
        repair(
            emitter,
            log,
            leftover_of(&self.reaped, self.unsettled),
            &self.children,
        );
        record_reaped(emitter, &self.reaped, None);
        let background = Session::take_background_handoff(&self.id)
            .map(|(_, reconciliation)| reconciliation)
            .unwrap_or_default();
        report_background(emitter, &background);
    }
}

/// The one thing a set of reaped records says about the turn's command.
///
/// A record that survives a resume is one this process did not settle, so an
/// `Unverified` record can come back on a later resume and belong to a turn of its
/// own. The record carries no call id and no turn id to tell which turn it came
/// from, so when more than one survives the verdicts cannot be attributed and the
/// weakest one is the honest answer. The order is `LeftAlone` first, then `Ended`,
/// then `Stopped`: uncertainty about whether the command is still running
/// dominates a claim that it was gone, and a confirmed stop is only claimed when
/// nothing beside it leaves the outcome open. A set that contains an unverified
/// record therefore never claims the command was stopped or gone. A single
/// survivor, the common case since every record this process settles is deleted,
/// reads the same either way.
///
/// `unsettled` says a record could not be settled at all and so produced no verdict
/// here. That record is a command that may still be running, and like another
/// turn's record it cannot be attributed, so it leaves the outcome open before
/// anything in `reaped` is ranked: a `Stopped` reached for a different record does
/// not outrank a command this process could not settle.
fn leftover_of(reaped: &[Reaped], unsettled: bool) -> Option<crate::recover::Leftover> {
    use crate::recover::Leftover;
    if unsettled {
        return Some(Leftover::LeftAlone);
    }
    let rank = |leftover: &Leftover| match leftover {
        Leftover::LeftAlone => 0,
        Leftover::Ended => 1,
        Leftover::Stopped => 2,
    };
    reaped
        .iter()
        .map(|reaped| match reaped {
            Reaped::Stopped { .. } => Leftover::Stopped,
            Reaped::Unverified { .. } => Leftover::LeftAlone,
            Reaped::Gone => Leftover::Ended,
        })
        .min_by_key(rank)
}

/// The `warning` code for what attachments did to a request.
const ATTACHMENTS_WARNING: &str = "attachments";

/// The ending an endpoint's content filter gives a reply it cut.
const CONTENT_FILTER_FINISH: &str = "content_filter";

/// The kind of input a part is and the blob it cites, when it is an attachment.
fn attachment_of(part: &ContentPart) -> Option<(Part, &BlobRef)> {
    match part {
        ContentPart::Image { blob, .. } => Some((Part::Image, blob)),
        ContentPart::Document { blob, .. } => Some((Part::Pdf, blob)),
        ContentPart::Audio { blob, .. } => Some((Part::Audio, blob)),
        _ => None,
    }
}

/// Whether a message from the person holds an attachment.
fn carries_attachment(message: &Message) -> bool {
    matches!(message, Message::User { content, .. } if content.iter().any(|part| attachment_of(part).is_some()))
}

/// What the model is told in place of an attachment it is declared not to take.
fn omitted_note(part: &ContentPart, model: &str) -> String {
    let (label, plural, name) = match part {
        ContentPart::Document { name, .. } => ("PDF", "PDFs", Some(name.as_str())),
        ContentPart::Image { name, .. } => ("image", "images", name.as_deref()),
        ContentPart::Audio { name, .. } => ("audio", "audio files", Some(name.as_str())),
        _ => ("attachment", "attachments", None),
    };
    match name {
        Some(name) => format!("[{label} {name} omitted: model {model} does not accept {plural}]"),
        None => format!("[{label} omitted: model {model} does not accept {plural}]"),
    }
}

fn last_req(slot: &Mutex<Option<ReqId>>) -> ReqId {
    slot.lock()
        .expect("the request slot is only locked here")
        .clone()
        .unwrap_or_else(|| ReqId::from("req_unknown"))
}

/// Whether an endpoint's name for the model that answered is the model that was
/// asked for: the same id, or one that extends the other with a tag (`@` or `:`)
/// or with `-` and a build number. A gateway may answer with the dated snapshot of
/// an alias, or with the short name for a qualified request.
///
/// After a `-` the first segment has to be three digits or more (`-2025-08-07`,
/// `-0613`, `-001`), because `-` also separates the models of a family:
/// `gpt-5-mini` is not `gpt-5`, and `claude-3-5` is not `claude-3`.
fn names_the_same_model(requested: &str, served: &str) -> bool {
    let extends = |long: &str, short: &str| {
        let Some(rest) = long.strip_prefix(short) else {
            return false;
        };
        if rest.starts_with(['@', ':']) {
            return true;
        }
        rest.strip_prefix('-')
            .and_then(|build| build.split(['-', '@', ':']).next())
            .is_some_and(|number| {
                number.len() >= 3 && number.bytes().all(|byte| byte.is_ascii_digit())
            })
    };
    requested == served || extends(served, requested) || extends(requested, served)
}

/// A round that reached `model.response` always has a finish reason; the fallback
/// only covers a reply cut short by cancellation.
fn finish_of(reply: &Reply) -> FinishReason {
    reply
        .finish
        .clone()
        .unwrap_or_else(|| FinishReason::new(FinishReason::STOP))
}

/// The broadcast view of one delta, or `None` for a delta that carries no content
/// of its own: `finish` is the reply's, and the reply is what `model.response`
/// records.
/// A running command's output, sent as it arrives and dropped with the call.
struct LiveTap<'a> {
    emitter: &'a Emitter,
    call_id: CallId,
}

impl OutputTap for LiveTap<'_> {
    fn output(&self, data: &str) {
        self.emitter.transient(EventPayload::ToolOutput {
            call_id: self.call_id.clone(),
            data: data.to_owned(),
        });
    }
}

/// A streamed field with a redactor active: safe prefixes leave as they arrive
/// and the held-back tail is flushed when the stream ends.
#[derive(Default)]
struct StreamedField {
    pending: String,
}

impl StreamedField {
    fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    fn push(&mut self, fragment: &str, pass: &RedactionPass) -> Option<String> {
        self.pending.push_str(fragment);
        let mut emitted = String::new();
        loop {
            let redaction = pass.stream(&self.pending);
            if redaction.consumed == 0 {
                break;
            }
            emitted.push_str(&redaction.text);
            let consumed = redaction.consumed.min(self.pending.len());
            self.pending.drain(..consumed);
            if self.pending.is_empty() {
                break;
            }
        }
        (!emitted.is_empty()).then_some(emitted)
    }

    fn finish(&mut self, pass: &RedactionPass) -> Option<String> {
        if self.pending.is_empty() {
            return None;
        }
        let mut text = std::mem::take(&mut self.pending);
        pass.text(&mut text);
        (!text.is_empty()).then_some(text)
    }
}

/// The ordered live stream of a reply when a redactor is active.
///
/// Reasoning precedes answer text, and both precede tool-call metadata. A field
/// that arrives while an earlier field still holds buffered bytes is deferred so
/// redacting one field never lets a later field overtake it on screen.
#[derive(Default)]
struct StreamedReply {
    reasoning: StreamedField,
    text: StreamedField,
    deferred_text: String,
    tool_meta: StreamedToolMeta,
}

impl StreamedReply {
    fn push(
        &mut self,
        req_id: &ReqId,
        delta: &ModelDelta,
        pass: &RedactionPass,
    ) -> Vec<EventPayload> {
        let mut events = Vec::new();
        match delta {
            ModelDelta::Reasoning { text, .. } => {
                if let Some(text) = self.reasoning.push(text, pass)
                    && let Some(event) = delta_event(
                        req_id,
                        &ModelDelta::Reasoning {
                            text,
                            details: None,
                            field: None,
                        },
                    )
                {
                    events.push(event);
                }
                self.release_deferred_text(req_id, pass, &mut events);
            }
            ModelDelta::Text { text } => {
                if self.reasoning.has_pending() {
                    self.deferred_text.push_str(text);
                } else if let Some(text) = self.text.push(text, pass)
                    && let Some(event) = delta_event(req_id, &ModelDelta::Text { text })
                {
                    events.push(event);
                }
            }
            ModelDelta::ToolCall { .. } => {
                if !self.reasoning.has_pending()
                    && self.deferred_text.is_empty()
                    && !self.text.has_pending()
                    && let Some(event) = self.tool_meta.push(req_id, delta, pass)
                {
                    events.push(event);
                }
            }
            ModelDelta::Served(_) | ModelDelta::Finish { .. } => {}
        }
        events
    }

    fn release_deferred_text(
        &mut self,
        req_id: &ReqId,
        pass: &RedactionPass,
        events: &mut Vec<EventPayload>,
    ) {
        if self.reasoning.has_pending() || self.deferred_text.is_empty() {
            return;
        }
        let deferred = std::mem::take(&mut self.deferred_text);
        if let Some(text) = self.text.push(&deferred, pass)
            && let Some(event) = delta_event(req_id, &ModelDelta::Text { text })
        {
            events.push(event);
        }
    }

    fn finish(&mut self, req_id: &ReqId, pass: &RedactionPass) -> Vec<EventPayload> {
        let mut events = Vec::new();
        if let Some(text) = self.reasoning.finish(pass)
            && let Some(event) = delta_event(
                req_id,
                &ModelDelta::Reasoning {
                    text,
                    details: None,
                    field: None,
                },
            )
        {
            events.push(event);
        }
        if !self.deferred_text.is_empty() {
            let deferred = std::mem::take(&mut self.deferred_text);
            self.text.pending.push_str(&deferred);
        }
        if let Some(text) = self.text.finish(pass)
            && let Some(event) = delta_event(req_id, &ModelDelta::Text { text })
        {
            events.push(event);
        }
        events
    }
}

/// Tool-call metadata that can stream while the redactor holds the arguments.
///
/// Arguments must be redacted as a whole document, so they stay buffered until
/// the attempt ends. The call's id and name carry no command content and can
/// still open the composing row at once, so the surface shows the action while
/// its arguments arrive.
#[derive(Default)]
struct StreamedToolMeta {
    seen: BTreeMap<u32, (Option<CallId>, Option<String>)>,
}

impl StreamedToolMeta {
    fn push(
        &mut self,
        req_id: &ReqId,
        delta: &ModelDelta,
        pass: &RedactionPass,
    ) -> Option<EventPayload> {
        let ModelDelta::ToolCall {
            index, id, name, ..
        } = delta
        else {
            return None;
        };
        // A legacy decoder reports a cumulative name, so a name partway through
        // `https://user:secret@host` can look like arbitrary text until `@host`
        // makes the credential recognizable. Only the fixed supported tool name
        // streams live; every other name waits for the whole-field-redacted call.
        if name.as_deref().is_some_and(|name| name != BASH_TOOL_NAME) {
            return None;
        }
        let (prior_id, prior_name) = self.seen.get(index).cloned().unwrap_or((None, None));
        let id = id.clone();
        let id_changed = id.is_some() && id != prior_id;
        let name = name.clone().map(|mut name| {
            pass.text(&mut name);
            name
        });
        let name_changed = name.is_some() && name != prior_name;
        if !id_changed && !name_changed {
            return None;
        }
        self.seen.insert(
            *index,
            (
                if id_changed { id.clone() } else { prior_id },
                if name_changed {
                    name.clone()
                } else {
                    prior_name
                },
            ),
        );
        let metadata = ModelDelta::ToolCall {
            index: *index,
            id: if id_changed { id } else { None },
            name: if name_changed { name } else { None },
            arguments: None,
        };
        delta_event(req_id, &metadata)
    }
}

/// The transient deltas for buffered tool calls, redacted as whole fields so a
/// secret split across provider chunks is matched before the frontend sees it.
fn redacted_tool_call_events(
    req_id: &ReqId,
    reply: &Reply,
    pass: &RedactionPass,
) -> Vec<EventPayload> {
    let mut events = Vec::new();
    for (index, call) in &reply.calls {
        let mut name = call.name.clone();
        pass.optional(&mut name);
        let mut arguments = call.arguments.clone();
        pass.arguments(&mut arguments);
        if name.is_none() && arguments.is_empty() {
            continue;
        }
        let delta = ModelDelta::ToolCall {
            index: *index,
            id: call.call_id.clone(),
            name,
            arguments: (!arguments.is_empty()).then_some(arguments),
        };
        if let Some(event) = delta_event(req_id, &delta) {
            events.push(event);
        }
    }
    events
}

fn delta_event(req_id: &ReqId, delta: &ModelDelta) -> Option<EventPayload> {
    let (reasoning, text, tool_call_delta) = match delta {
        // A delta that carries only structured entries has no thought to draw,
        // and an empty one is a blank row on a surface. The entries are recorded
        // with the reply, not shown.
        ModelDelta::Reasoning { text, .. } if text.is_empty() => return None,
        ModelDelta::Reasoning { text, .. } => (Some(text.clone()), None, None),
        // Who served the reply is a fact for the committed record, not something
        // a surface draws as it streams.
        ModelDelta::Served(_) => return None,
        ModelDelta::Text { text } => (None, Some(text.clone()), None),
        ModelDelta::ToolCall {
            index,
            id,
            name,
            arguments,
        } => (
            None,
            None,
            Some(ToolCallDelta {
                index: *index,
                id: id.clone(),
                name: name.clone(),
                arguments: arguments.clone(),
            }),
        ),
        ModelDelta::Finish { .. } => return None,
    };
    Some(EventPayload::ModelDelta {
        req_id: req_id.clone(),
        reasoning,
        text,
        tool_call_delta,
    })
}

/// What one model round produced.
enum Round {
    Reply(Reply),
    /// The turn was cancelled while the reply was streaming.
    Interrupted(Reply),
    /// The round failed, carrying whatever the model had said before it did.
    Failed {
        error: Error,
        said: Reply,
    },
    /// A `ModelRequest` hook ended the turn before the model was asked.
    Stopped(Verdict),
}

/// A sink failure that has to reach the person running the turn.
///
/// Who ended the turn, when a plugin did.
fn stopped_by(verdict: &Verdict) -> Option<StoppedBy> {
    match verdict {
        Verdict::Stop { plugin, reason } => Some(StoppedBy {
            plugin: plugin.clone(),
            reason: reason.clone(),
        }),
        Verdict::Continue
        | Verdict::Deny { .. }
        | Verdict::Allow { .. }
        | Verdict::Ask { .. }
        | Verdict::Block { .. } => None,
    }
}

/// The turn is not closed: the log cannot take a `turn.finished` it would trust
/// either, so the session stops mid-turn and recovery finishes it the next time
/// the session is opened.
fn store_error(error: SinkError) -> Error {
    Error::Other(format!("the session log could not be written: {error}"))
}

/// What the model said, assembled from its deltas.
#[derive(Clone, Debug)]
struct Reply {
    req_id: ReqId,
    /// What the model thought before it said anything, in the order it arrived.
    reasoning: String,
    /// The field that thought arrived in, when all of it came from somewhere
    /// other than `reasoning_content`.
    reasoning_field: Option<ReasoningField>,
    /// The structured entries that came with the reasoning, in arrival order.
    reasoning_details: Option<Vec<serde_json::Value>>,
    /// Who the endpoint said served the reply. Event-only: it never reaches the
    /// transcript or the parsed-reply blob.
    served: Option<servo_agent_sdk::ServedBy>,
    text: String,
    calls: BTreeMap<u32, PartialCall>,
    finish: Option<FinishReason>,
    usage: Usage,
    latency_ms: u64,
    /// How long it reasoned before it produced anything. Measured once, at the
    /// first thought, so the number says what the wait was rather than what the
    /// whole round cost.
    thought_ms: Option<u64>,
}

impl Default for Reply {
    fn default() -> Self {
        Self {
            req_id: ReqId::from("req_unknown"),
            reasoning: String::new(),
            reasoning_field: None,
            reasoning_details: None,
            served: None,
            text: String::new(),
            calls: BTreeMap::new(),
            finish: None,
            usage: Usage::default(),
            latency_ms: 0,
            thought_ms: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct PartialCall {
    call_id: Option<CallId>,
    name: Option<String>,
    arguments: String,
}

impl Reply {
    fn apply(&mut self, delta: ModelDelta) {
        match delta {
            ModelDelta::Reasoning {
                text,
                details,
                field,
            } => {
                // Marked only when every fragment carried the mark: one fragment
                // of `reasoning_content` makes the whole thought that.
                if !text.is_empty() {
                    self.reasoning_field = if self.reasoning.is_empty() {
                        field
                    } else {
                        self.reasoning_field.and(field)
                    };
                }
                self.reasoning.push_str(&text);
                if let Some(details) = details {
                    crate::reasoning_details::append(
                        self.reasoning_details.get_or_insert_with(Vec::new),
                        details,
                    );
                }
            }
            ModelDelta::Served(served) => self.served = Some(served),
            ModelDelta::Text { text } => self.text.push_str(&text),
            ModelDelta::ToolCall {
                index,
                id,
                name,
                arguments,
            } => {
                let call = self.calls.entry(index).or_default();
                if let Some(id) = id {
                    call.call_id = Some(id);
                }
                if let Some(name) = name {
                    call.name = Some(name);
                }
                if let Some(arguments) = arguments {
                    call.arguments.push_str(&arguments);
                }
            }
            ModelDelta::Finish {
                finish_reason,
                usage,
            } => {
                self.finish = Some(finish_reason);
                self.usage = usage;
            }
        }
    }

    /// The calls in the order the model made them. A call that arrived without an
    /// id still counts, so the transcript keeps one result per call.
    fn calls(&self) -> Vec<ToolCall> {
        self.calls
            .values()
            .map(|call| ToolCall {
                call_id: call
                    .call_id
                    .clone()
                    .unwrap_or_else(|| CallId::from("call_unknown")),
                name: call.name.clone().unwrap_or_default(),
                arguments_raw: call.arguments.clone(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use futures::stream::BoxStream;
    use servo_agent_sdk::{FinishReason, ModelDelta, ModelRequest, PromptEnv, Usage, WireRequest};
    use servo_agent_sdk::{Provider, Reaped};
    use tokio_util::sync::CancellationToken;

    use super::leftover_of;
    use crate::recover::Leftover;
    use crate::{
        DiscardEvents, LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Shell, ShellSettings,
    };

    use super::{
        CallId, Emitter, EndReason, Message, MsgId, ResumeFindings, Session, SessionSettings,
        ToolCall,
    };

    /// A spill that could not be written leaves `output_path` empty while the text
    /// the hooks are handed is still a shortened view. The flag has to follow the
    /// shell's truncation, or a hook's rewrite would replace the command's own
    /// byte and line totals with the counts of the shorter text it wrote.
    #[tokio::test]
    async fn a_truncated_output_that_was_not_saved_is_still_truncated() {
        let scratch =
            std::env::temp_dir().join(format!("servo-hook-output-{}", std::process::id()));
        std::fs::remove_dir_all(&scratch).ok();
        std::fs::create_dir_all(&scratch).expect("the scratch directory is made");
        let blocker = scratch.join("blocked");
        std::fs::write(&blocker, b"not a directory").expect("the blocker is written");
        let mut settings = ShellSettings::new(&scratch);
        settings.outputs_dir = Some(blocker.join("outputs"));
        settings.inline_output_lines = 20;
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

        let outcome = shell
            .run(
                super::ShellCall {
                    call_id: "call_test",
                    command: "for i in $(seq 1 100); do echo line $i; done",
                    dir: None,
                    timeout_s: Some(30),
                    grant: None,
                },
                &CancellationToken::new(),
            )
            .await
            .expect("a failed spill is not a failed call");
        assert_eq!(outcome.output_path, None, "the spill did not land");
        let wrote = (outcome.output_bytes, outcome.output_lines);

        let mut output = super::hook_output(&CallId::from("call_test"), &outcome);
        assert!(output.truncated, "the hooks were handed a shortened view");
        output.set_text("the tail, rewritten");
        assert_eq!(
            (output.output_bytes, output.output_lines),
            wrote,
            "the rewrite left what the command wrote alone"
        );
        std::fs::remove_dir_all(&scratch).ok();
    }

    /// The pairing test never asks a model anything.
    struct UnusedProvider;

    #[async_trait]
    impl Provider for UnusedProvider {
        fn id(&self) -> &str {
            "test"
        }

        fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
            Err(super::Error::Other("the test never encodes".to_owned()))
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            Err(super::Error::Other("the test never sends".to_owned()))
        }
    }

    fn settings(cwd: &Path) -> SessionSettings {
        SessionSettings {
            session_id: "sess_1".into(),
            parent_id: None,
            depth: 0,
            cwd: cwd.display().to_string(),
            model: "test".to_owned(),
            provider: "test".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "none".to_owned(),
            servo_version: "0.0.0".to_owned(),
            plugins: Vec::new(),
            params: serde_json::Map::new(),
            retry: RetryPolicy::immediate(),
            blobs: None,
            providers: None,
            dispatcher: None,
            hooks: Vec::new(),
            hook_timeouts: super::BTreeMap::new(),
            session_dir: None,
            reasoning: crate::config::ReasoningProfile::default(),
            reasoning_effort: None,
        }
    }

    fn session(cwd: &Path) -> Session {
        started(settings(cwd), cwd, Arc::new(DiscardEvents))
    }

    /// A session over a sink the test chose, which is how a test holds a write
    /// open while something else reaches for the same record.
    fn started(set: SessionSettings, cwd: &Path, sink: Arc<dyn crate::EventSink>) -> Session {
        Session::start(
            set,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            Emitter::new(sink),
        )
    }

    /// A session closed before its first turn is still usable, so its commands
    /// have to still be reachable: the dispatcher is the session's only one, and
    /// stopping it refuses admission for good, leaving every `bash` a later turn
    /// runs pointed at a shim that cannot connect.
    #[tokio::test]
    async fn a_close_before_the_first_turn_leaves_the_commands_where_they_were() {
        let home = tempfile::tempdir().expect("temp dir");
        // A runtime directory has to be one only this user can write to.
        let private = std::os::unix::fs::PermissionsExt::from_mode(0o700);
        std::fs::set_permissions(home.path(), private).expect("the directory is made private");
        let socket = home.path().join("dispatch.sock");
        let dispatcher = crate::dispatch::Dispatcher::start_at(
            socket.clone(),
            None,
            None,
            &[],
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        )
        .expect("a dispatcher starts");
        assert!(socket.exists());

        let cwd = std::env::temp_dir();
        let mut settings = settings(&cwd);
        settings.dispatcher = Some(Arc::new(dispatcher));
        let mut session = Session::start(
            settings,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(DiscardEvents)),
        );

        session
            .end(EndReason::Completed)
            .await
            .expect("a close before anything began");
        assert!(
            socket.exists(),
            "a close before the first turn took the session's commands away"
        );

        // The socket still goes when the session does: the close left it for the
        // turns that may follow, not for the process to keep.
        drop(session);
        assert!(!socket.exists(), "{}", socket.display());
    }

    #[tokio::test]
    async fn a_close_before_the_first_turn_leaves_the_resumed_trace_open() {
        use opentelemetry_sdk::error::OTelSdkResult;
        use opentelemetry_sdk::trace::{SpanData, SpanExporter};
        use servo_agent_sdk::{EventPayload, SessionId, TurnId};

        #[derive(Debug)]
        struct RecordingExporter(Arc<Mutex<Vec<SpanData>>>);

        impl SpanExporter for RecordingExporter {
            fn export(
                &self,
                batch: Vec<SpanData>,
            ) -> impl std::future::Future<Output = OTelSdkResult> + Send {
                self.0
                    .lock()
                    .expect("no test poisons the lock")
                    .extend(batch);
                async move { Ok(()) }
            }

            fn shutdown_with_timeout(&self, _timeout: std::time::Duration) -> OTelSdkResult {
                Ok(())
            }
        }

        let cwd = std::env::temp_dir();
        let mut session = session(&cwd);
        let spans = Arc::new(Mutex::new(Vec::new()));
        let telemetry =
            crate::Telemetry::with_exporter(RecordingExporter(Arc::clone(&spans)), false);
        let session_id = SessionId::from("sess_1");
        session.emitter().attach_telemetry(&telemetry, &session_id);
        session.emitter().commit(EventPayload::SessionResumed {
            recovered_events: 2,
            dropped_bytes: 0,
            servo_version: "0.0.0".into(),
            system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("abc"),
            system_prompt_blob: servo_agent_sdk::BlobRef::new("sha256:abc"),
            model: None,
            provider: None,
            reasoning_effort: None,
        });

        session
            .end(EndReason::Completed)
            .await
            .expect("a close before the first turn");
        session.emitter().commit(EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        session.emitter().commit(EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: servo_agent_sdk::TurnReason::Completed,
            stopped_by: None,
        });
        session.emitter().end_telemetry("completed", false).await;
        telemetry.shutdown(std::time::Duration::from_secs(1));

        let spans = spans.lock().expect("no test poisons the lock");
        let session_span = spans
            .iter()
            .find(|span| span.name == "servo.session")
            .expect("the resumed session span exists");
        let turn_span = spans
            .iter()
            .find(|span| span.name == "servo.turn")
            .expect("a later turn span exists");
        assert_eq!(
            turn_span.parent_span_id,
            session_span.span_context.span_id(),
            "a pre-turn close must not finish the trace later turns parent under"
        );
    }

    /// A sink whose every write fails, so the latch has something to hold.
    struct FailingSink;

    impl crate::EventSink for FailingSink {
        fn write(&self, _event: servo_agent_sdk::Event) -> std::io::Result<()> {
            Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "no space left on device",
            ))
        }
    }

    /// The frontend rendered whatever the sink said, so the session has to be
    /// able to name the write failure that stopped the record. Opening a session
    /// writes nothing, so the failure comes from what it is first asked to do.
    #[tokio::test]
    async fn the_first_sink_failure_is_readable_from_the_session() {
        let cwd = std::env::temp_dir();
        let mut session = Session::start(
            settings(&cwd),
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(FailingSink)),
        );
        assert!(
            session.log_failure().is_none(),
            "an opened session wrote to its log"
        );

        let cancel = CancellationToken::new();
        let _ = session.send("hello", &cancel).await;

        let failure = session.log_failure().expect("the sink failed");
        assert_eq!(failure.kind(), std::io::ErrorKind::StorageFull);
        assert!(failure.to_string().contains("no space left on device"));
    }

    /// A model table that resolves any `provider/model` it is handed and refuses
    /// the one name it is told to: a test needs the switch, not an endpoint.
    #[derive(Debug)]
    struct AnyModel {
        refuse: &'static str,
    }

    impl super::Providers for AnyModel {
        fn resolve(
            &self,
            spec: &str,
        ) -> super::Result<(
            Arc<dyn Provider>,
            super::ModelChoice,
            super::ReasoningProfile,
        )> {
            if spec == self.refuse {
                return Err(servo_agent_sdk::Error::Invalid(format!(
                    "no model named `{spec}`"
                )));
            }
            let (provider, model) = spec
                .split_once('/')
                .expect("a test names a model as provider/model");
            Ok((
                Arc::new(UnusedProvider),
                super::ModelChoice {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                    api: "chat_completions".to_owned(),
                },
                crate::config::ReasoningProfile::default(),
            ))
        }
    }

    /// The switch is a committed event, so the log says which model produced which
    /// turn, and the session asks the new one from the next turn on.
    #[tokio::test]
    async fn a_model_switch_is_committed_and_used_from_the_next_turn() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(AnyModel {
            refuse: "nobody/none",
        }));
        let mut session = Session::start(
            set,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );

        // Only a session that started can record a switch, so it starts first.
        let cancel = CancellationToken::new();
        let _ = session.send("hello", &cancel).await;

        let choice = session
            .set_model("beta/other")
            .await
            .expect("the switch resolves");

        assert_eq!(choice.model, "other");
        assert_eq!(session.model_selector(), "beta/other");
        let last = keeps.events().pop().expect("a switch is recorded");
        assert!(
            matches!(
                &last.payload,
                servo_agent_sdk::EventPayload::ModelChanged { provider, model, .. }
                    if provider == "beta" && model == "other"
            ),
            "{last:?}"
        );
    }

    /// A switch made before the first message is not lost and not recorded
    /// twice: the identity the first message writes carries the model it chose.
    #[tokio::test]
    async fn a_switch_before_the_first_message_is_what_the_identity_records() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(AnyModel {
            refuse: "nobody/none",
        }));
        let mut session = Session::start(
            set,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );

        session
            .set_model("beta/other")
            .await
            .expect("the switch resolves");
        assert!(
            keeps.events().is_empty(),
            "an unstarted session recorded a switch"
        );

        let cancel = CancellationToken::new();
        let _ = session.send("hello", &cancel).await;

        match &committed(&keeps)[0].payload {
            servo_agent_sdk::EventPayload::SessionCreated {
                provider, model, ..
            } => {
                assert_eq!(provider, "beta");
                assert_eq!(model, "other");
            }
            other => panic!("expected the identity first, got {other:?}"),
        }
        assert!(
            committed_of(&keeps, |payload| matches!(
                payload,
                servo_agent_sdk::EventPayload::ModelChanged { .. }
            ))
            .is_empty(),
            "the identity already says which model the session is on"
        );
    }

    fn reasoning_profile(
        default: Option<&str>,
        levels: &[&str],
    ) -> crate::config::ReasoningProfile {
        crate::config::ReasoningProfile {
            supported: levels
                .iter()
                .map(|level| servo_agent_sdk::ReasoningEffort::parse(*level).unwrap())
                .collect(),
            default: default.map(|level| servo_agent_sdk::ReasoningEffort::parse(level).unwrap()),
            ..Default::default()
        }
    }

    fn session_with_settings(
        cwd: &Path,
        keeps: &Keeps,
        set: SessionSettings,
        provider: Arc<dyn Provider>,
    ) -> Session {
        Session::start(
            set,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            provider,
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        )
    }

    #[derive(Debug)]
    struct EffortModels;

    impl super::Providers for EffortModels {
        fn resolve(
            &self,
            spec: &str,
        ) -> super::Result<(
            Arc<dyn Provider>,
            super::ModelChoice,
            crate::config::ReasoningProfile,
        )> {
            let (provider, model) = spec
                .split_once('/')
                .expect("a test names a model as provider/model");
            let reasoning = match spec {
                "alpha/keep" => reasoning_profile(None, &["low", "high"]),
                "beta/b" => reasoning_profile(Some("medium"), &["medium"]),
                "gamma/multi" => reasoning_profile(Some("medium"), &["low", "medium", "high"]),
                "beta/none" => reasoning_profile(None, &[]),
                "delta/refusing" => reasoning_profile(Some("medium"), &["medium"]),
                other => {
                    return Err(servo_agent_sdk::Error::Invalid(format!(
                        "no model named `{other}`"
                    )));
                }
            };
            let served: Arc<dyn Provider> = match spec {
                "delta/refusing" => Arc::new(RefusingEffortProvider),
                _ => Arc::new(UnusedProvider),
            };
            Ok((
                served,
                super::ModelChoice {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                    api: "chat_completions".to_owned(),
                },
                reasoning,
            ))
        }
    }

    struct RefusingEffortProvider;

    #[async_trait]
    impl Provider for RefusingEffortProvider {
        fn id(&self) -> &str {
            "test"
        }

        fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
            Err(super::Error::Other("the test never encodes".to_owned()))
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        fn accepts_reasoning_effort(
            &self,
            effort: &servo_agent_sdk::ReasoningEffort,
        ) -> super::Result<()> {
            Err(servo_agent_sdk::Error::Invalid(format!(
                "this provider cannot carry reasoning effort `{effort}`"
            )))
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            Err(super::Error::Other("the test never sends".to_owned()))
        }
    }

    /// An override before the first message is part of `session.created`, not
    /// a separate event.
    #[tokio::test]
    async fn a_reasoning_change_before_the_first_message_is_what_the_identity_records() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.reasoning = reasoning_profile(Some("high"), &["low", "high"]);
        let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));

        let info = session
            .set_reasoning(Some("low"))
            .expect("low is supported");
        assert_eq!(info.effort.as_deref(), Some("low"));
        assert_eq!(info.supported, ["low", "high"]);
        assert!(keeps.events().is_empty(), "nothing is sealed yet");

        let _ = session.send("hello", &CancellationToken::new()).await;

        let created = committed_of(&keeps, |payload| {
            matches!(
                payload,
                servo_agent_sdk::EventPayload::SessionCreated { .. }
            )
        });
        assert!(
            matches!(
                &created[..],
                [servo_agent_sdk::EventPayload::SessionCreated {
                    reasoning_effort: Some(effort),
                    ..
                }] if effort.as_str() == "low"
            ),
            "{created:?}"
        );
        assert!(
            committed_of(&keeps, |payload| matches!(
                payload,
                servo_agent_sdk::EventPayload::ReasoningChanged { .. }
            ))
            .is_empty(),
            "the identity already records the effort"
        );
    }

    #[tokio::test]
    async fn setting_reasoning_effort_commits_once_and_validates_the_level_and_encoder() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.reasoning = reasoning_profile(Some("high"), &["low", "high"]);
        let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
        let _ = session.send("hello", &CancellationToken::new()).await;

        let selector = crate::child::ReasoningSelector::new(session.reasoning_info());
        session.share_reasoning(&selector);

        let info = session
            .set_reasoning(Some("low"))
            .expect("low is supported");
        assert_eq!(info.effort.as_deref(), Some("low"));
        assert_eq!(selector.get().effort.as_deref(), Some("low"));
        let changed = committed_of(&keeps, |payload| {
            matches!(
                payload,
                servo_agent_sdk::EventPayload::ReasoningChanged { .. }
            )
        });
        assert!(
            matches!(
                &changed[..],
                [servo_agent_sdk::EventPayload::ReasoningChanged {
                    reasoning_effort: Some(effort),
                }] if effort.as_str() == "low"
            ),
            "{changed:?}"
        );

        let before = keeps.events().len();
        let same = session
            .set_reasoning(Some("low"))
            .expect("a no-op succeeds");
        assert_eq!(same.effort.as_deref(), Some("low"));
        assert_eq!(
            keeps.events().len(),
            before,
            "asking for the level in use records nothing"
        );

        let error = session
            .set_reasoning(Some("max"))
            .expect_err("max is not declared");
        assert!(
            error.to_string().contains("supported: low, high"),
            "{error}"
        );
        assert_eq!(keeps.events().len(), before);

        let error = session
            .set_reasoning(Some("low high"))
            .expect_err("a level is one token");
        assert!(error.to_string().contains("single token"), "{error}");
        assert_eq!(session.reasoning_info().effort.as_deref(), Some("low"));

        let cleared = session.set_reasoning(None).expect("clearing is allowed");
        assert_eq!(
            cleared.effort.as_deref(),
            Some("high"),
            "falls back to the default"
        );
        let last = committed(&keeps).pop().expect("a clearing event");
        assert!(
            matches!(
                last.payload,
                servo_agent_sdk::EventPayload::ReasoningChanged {
                    reasoning_effort: None
                }
            ),
            "{last:?}"
        );

        let mut refusing = settings(&cwd);
        refusing.reasoning = reasoning_profile(None, &["low"]);
        let mut refusing_session = session_with_settings(
            &cwd,
            &Keeps::default(),
            refusing,
            Arc::new(RefusingEffortProvider),
        );
        let error = refusing_session
            .set_reasoning(Some("low"))
            .expect_err("the encoder cannot carry the level");
        assert!(error.to_string().contains("cannot carry"), "{error}");
        assert_eq!(refusing_session.reasoning_info().effort, None);
    }

    #[tokio::test]
    async fn switching_models_remembers_the_effort_for_each_provider_model() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.provider = "alpha".to_owned();
        set.model = "keep".to_owned();
        set.reasoning = reasoning_profile(None, &["low", "high"]);
        set.providers = Some(Arc::new(EffortModels));
        let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
        let _ = session.send("hello", &CancellationToken::new()).await;
        session
            .set_reasoning(Some("high"))
            .expect("high is supported");
        let before_gamma = committed(&keeps).len();

        session
            .set_model("gamma/multi")
            .await
            .expect("the switch resolves");
        let after_gamma = committed(&keeps);
        assert_eq!(
            after_gamma.len(),
            before_gamma + 2,
            "the switch and the fallback to the new model's default"
        );
        assert!(matches!(
            &after_gamma[before_gamma].payload,
            servo_agent_sdk::EventPayload::ModelChanged { provider, model, .. }
                if provider == "gamma" && model == "multi"
        ));
        assert!(matches!(
            &after_gamma[before_gamma + 1].payload,
            servo_agent_sdk::EventPayload::ReasoningChanged {
                reasoning_effort: None
            }
        ));
        assert_eq!(
            session.reasoning_info().effort.as_deref(),
            Some("medium"),
            "a model with no remembered level uses its own default"
        );
        session
            .set_reasoning(Some("low"))
            .expect("low is supported");
        let before_return = committed(&keeps).len();

        session
            .set_model("alpha/keep")
            .await
            .expect("the switch back resolves");
        let after_return = committed(&keeps);
        assert_eq!(
            after_return.len(),
            before_return + 2,
            "the switch and the remembered level"
        );
        assert!(matches!(
            &after_return[before_return].payload,
            servo_agent_sdk::EventPayload::ModelChanged { provider, model, .. }
                if provider == "alpha" && model == "keep"
        ));
        assert!(matches!(
            &after_return[before_return + 1].payload,
            servo_agent_sdk::EventPayload::ReasoningChanged {
                reasoning_effort: Some(effort)
            } if effort.as_str() == "high"
        ));
        assert_eq!(session.reasoning_info().effort.as_deref(), Some("high"));

        session
            .set_model("gamma/multi")
            .await
            .expect("the second switch resolves");
        assert_eq!(
            session.reasoning_info().effort.as_deref(),
            Some("low"),
            "the other model keeps its own remembered level"
        );

        session.set_reasoning(None).expect("clearing is allowed");
        session
            .set_model("alpha/keep")
            .await
            .expect("the switch back resolves");
        session
            .set_model("gamma/multi")
            .await
            .expect("the switch away resolves");
        assert_eq!(
            session.reasoning_info().effort.as_deref(),
            Some("medium"),
            "clearing forgets the level and returns to the model default"
        );
    }

    #[tokio::test]
    async fn resume_keeps_a_supported_effort_lets_the_flag_win_and_clears_an_unsupported_one() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.reasoning = reasoning_profile(None, &["low", "high"]);
        let mut first = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
        let _ = first.send("hello", &CancellationToken::new()).await;
        first.set_reasoning(Some("low")).expect("low is supported");
        let events = committed(&keeps);
        drop(first);

        let render = || {
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            )
        };
        let mut resumed_set = settings(&cwd);
        resumed_set.reasoning = reasoning_profile(None, &["low", "high"]);
        let resumed = Session::resume(
            resumed_set,
            render(),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(Keeps::default())),
            &crate::recover::StoredLog::new(events.clone()),
            ResumeFindings::default(),
        );
        assert_eq!(resumed.reasoning_info().effort.as_deref(), Some("low"));

        let keeps_override = Keeps::default();
        let mut override_set = settings(&cwd);
        override_set.reasoning = reasoning_profile(None, &["low", "high"]);
        override_set.reasoning_effort =
            Some(servo_agent_sdk::ReasoningEffort::parse("high").unwrap());
        let resumed_override = Session::resume(
            override_set,
            render(),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps_override.clone())),
            &crate::recover::StoredLog::new(events.clone()),
            ResumeFindings::default(),
        );
        assert_eq!(
            resumed_override.reasoning_info().effort.as_deref(),
            Some("high")
        );
        let opened = committed_of(&keeps_override, on_resumed);
        assert!(
            matches!(
                &opened[..],
                [servo_agent_sdk::EventPayload::SessionResumed {
                    reasoning_effort: Some(effort),
                    ..
                }] if effort.as_str() == "high"
            ),
            "{opened:?}"
        );

        let keeps_drop = Keeps::default();
        let mut drop_set = settings(&cwd);
        drop_set.reasoning = reasoning_profile(Some("medium"), &["medium"]);
        let resumed_drop = Session::resume(
            drop_set,
            render(),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps_drop.clone())),
            &crate::recover::StoredLog::new(events),
            ResumeFindings::default(),
        );
        assert_eq!(
            resumed_drop.reasoning_info().effort.as_deref(),
            Some("medium")
        );
        let opened = committed(&keeps_drop)
            .into_iter()
            .map(|e| e.payload)
            .collect::<Vec<_>>();
        let resumed_at = opened
            .iter()
            .position(|p| matches!(p, servo_agent_sdk::EventPayload::SessionResumed { .. }))
            .expect("session.resumed");
        let cleared_at = opened
            .iter()
            .position(|p| {
                matches!(
                    p,
                    servo_agent_sdk::EventPayload::ReasoningChanged {
                        reasoning_effort: None
                    }
                )
            })
            .expect("the unsupported override was cleared");
        assert!(cleared_at > resumed_at, "clearing follows session.resumed");
    }

    #[tokio::test]
    async fn resume_restores_each_provider_models_remembered_effort() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.provider = "alpha".to_owned();
        set.model = "keep".to_owned();
        set.reasoning = reasoning_profile(None, &["low", "high"]);
        set.providers = Some(Arc::new(EffortModels));
        let mut first = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
        let _ = first.send("hello", &CancellationToken::new()).await;
        first
            .set_reasoning(Some("high"))
            .expect("high is supported");
        first
            .set_model("gamma/multi")
            .await
            .expect("the switch resolves");
        first.set_reasoning(Some("low")).expect("low is supported");
        first
            .set_model("alpha/keep")
            .await
            .expect("the switch back resolves");
        let events = committed(&keeps);
        drop(first);

        let render = || {
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            )
        };
        let mut resumed_set = settings(&cwd);
        resumed_set.provider = "alpha".to_owned();
        resumed_set.model = "keep".to_owned();
        resumed_set.reasoning = reasoning_profile(None, &["low", "high"]);
        resumed_set.providers = Some(Arc::new(EffortModels));
        let mut resumed = Session::resume(
            resumed_set,
            render(),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(Keeps::default())),
            &crate::recover::StoredLog::new(events.clone()),
            ResumeFindings::default(),
        );
        assert_eq!(
            resumed.reasoning_info().effort.as_deref(),
            Some("high"),
            "the resumed model keeps its remembered level"
        );
        resumed
            .set_model("gamma/multi")
            .await
            .expect("the switch resolves");
        assert_eq!(
            resumed.reasoning_info().effort.as_deref(),
            Some("low"),
            "the other model still remembers its own level"
        );

        let keeps_switch = Keeps::default();
        let mut switch_set = settings(&cwd);
        switch_set.provider = "gamma".to_owned();
        switch_set.model = "multi".to_owned();
        switch_set.reasoning = reasoning_profile(Some("medium"), &["low", "medium", "high"]);
        switch_set.providers = Some(Arc::new(EffortModels));
        let switched = Session::resume(
            switch_set,
            render(),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps_switch.clone())),
            &crate::recover::StoredLog::new(events),
            ResumeFindings::default(),
        );
        assert_eq!(
            switched.reasoning_info().effort.as_deref(),
            Some("low"),
            "resuming on another model restores that model's remembered level"
        );
        let opened = committed(&keeps_switch)
            .into_iter()
            .map(|e| e.payload)
            .collect::<Vec<_>>();
        let resumed_at = opened
            .iter()
            .position(|p| matches!(p, servo_agent_sdk::EventPayload::SessionResumed { .. }))
            .expect("session.resumed");
        assert!(
            opened[resumed_at..].iter().any(|p| matches!(
                p,
                servo_agent_sdk::EventPayload::ReasoningChanged {
                    reasoning_effort: Some(effort)
                } if effort.as_str() == "low"
            )),
            "the remembered level is recorded after session.resumed: {opened:?}"
        );
    }

    /// A session on `alpha/keep` or `gamma/multi`, able to switch between them.
    fn effort_settings(cwd: &std::path::Path, spec: &str) -> SessionSettings {
        let (provider, model) = spec.split_once('/').expect("provider/model");
        let mut set = settings(cwd);
        set.provider = provider.to_owned();
        set.model = model.to_owned();
        set.reasoning = match spec {
            "alpha/keep" => reasoning_profile(None, &["low", "high"]),
            _ => reasoning_profile(Some("medium"), &["low", "medium", "high"]),
        };
        set.providers = Some(Arc::new(EffortModels));
        set
    }

    fn resume_effort_session(
        set: SessionSettings,
        events: Vec<servo_agent_sdk::Event>,
    ) -> (Session, Keeps) {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let prompt = crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
            &servo_agent_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        );
        let session = Session::resume(
            set,
            prompt,
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
            &crate::recover::StoredLog::new(events),
            ResumeFindings::default(),
        );
        (session, keeps)
    }

    fn remembered(events: &[servo_agent_sdk::Event], spec: &str) -> Option<String> {
        let (provider, model) = spec.split_once('/').expect("provider/model");
        super::reasoning_memory(events)
            .get(&(provider.to_owned(), model.to_owned()))
            .map(|effort| effort.as_str().to_owned())
    }

    /// The log of a session that ran on `alpha/keep` at `high`.
    async fn alpha_at_high() -> Vec<servo_agent_sdk::Event> {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let set = effort_settings(&cwd, "alpha/keep");
        let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
        let _ = session.send("hello", &CancellationToken::new()).await;
        session
            .set_reasoning(Some("high"))
            .expect("high is supported");
        committed(&keeps)
    }

    #[tokio::test]
    async fn a_resume_flag_is_recorded_for_a_new_model_even_at_the_stored_level() {
        let cwd = std::env::temp_dir();
        let mut events = alpha_at_high().await;
        let mut set = effort_settings(&cwd, "gamma/multi");
        set.reasoning_effort = servo_agent_sdk::ReasoningEffort::parse("high").ok();

        let (_session, keeps) = resume_effort_session(set, events.clone());
        events.extend(committed(&keeps));

        assert_eq!(remembered(&events, "gamma/multi").as_deref(), Some("high"));
    }

    /// A process can die between `model.changed` and the `reasoning.changed`
    /// that follows it, which leaves the old model's level in the log.
    #[tokio::test]
    async fn a_resume_after_a_half_written_switch_uses_the_targets_own_level() {
        let cwd = std::env::temp_dir();
        let mut events = alpha_at_high().await;
        events.push(servo_agent_sdk::Event::transient(
            servo_agent_sdk::EventPayload::ModelChanged {
                provider: "gamma".to_owned(),
                model: "multi".to_owned(),
                api: "chat_completions".to_owned(),
            },
        ));

        let (session, keeps) =
            resume_effort_session(effort_settings(&cwd, "gamma/multi"), events.clone());
        events.extend(committed(&keeps));

        assert_eq!(
            session.reasoning_info().effort.as_deref(),
            Some("medium"),
            "the target's default, not the previous model's level"
        );
        assert_eq!(remembered(&events, "gamma/multi"), None);
        assert_eq!(remembered(&events, "alpha/keep").as_deref(), Some("high"));
    }

    #[tokio::test]
    async fn a_resume_flag_after_a_half_written_switch_is_recorded_for_the_target() {
        let cwd = std::env::temp_dir();
        let mut events = alpha_at_high().await;
        events.push(servo_agent_sdk::Event::transient(
            servo_agent_sdk::EventPayload::ModelChanged {
                provider: "gamma".to_owned(),
                model: "multi".to_owned(),
                api: "chat_completions".to_owned(),
            },
        ));
        let mut set = effort_settings(&cwd, "gamma/multi");
        set.reasoning_effort = servo_agent_sdk::ReasoningEffort::parse("high").ok();

        let (_session, keeps) = resume_effort_session(set, events.clone());
        events.extend(committed(&keeps));

        assert_eq!(remembered(&events, "gamma/multi").as_deref(), Some("high"));
    }

    /// A log whose `gamma/multi` remembers a level it no longer declares, left
    /// on `alpha/keep`.
    async fn gamma_remembers_a_withdrawn_level() -> Vec<servo_agent_sdk::Event> {
        use servo_agent_sdk::{Event, EventPayload};
        let mut events = alpha_at_high().await;
        let switch = |provider: &str, model: &str| {
            Event::transient(EventPayload::ModelChanged {
                provider: provider.to_owned(),
                model: model.to_owned(),
                api: "chat_completions".to_owned(),
            })
        };
        let level = |effort: &str| {
            Event::transient(EventPayload::ReasoningChanged {
                reasoning_effort: servo_agent_sdk::ReasoningEffort::parse(effort).ok(),
            })
        };
        events.push(switch("gamma", "multi"));
        events.push(level("max"));
        events.push(switch("alpha", "keep"));
        events.push(Event::transient(EventPayload::ReasoningChanged {
            reasoning_effort: None,
        }));
        events
    }

    #[tokio::test]
    async fn switching_to_a_model_that_withdrew_its_remembered_level_records_the_removal() {
        let cwd = std::env::temp_dir();
        let mut events = gamma_remembers_a_withdrawn_level().await;
        let (mut session, keeps) =
            resume_effort_session(effort_settings(&cwd, "alpha/keep"), events.clone());

        session
            .set_model("gamma/multi")
            .await
            .expect("the switch resolves");
        events.extend(committed(&keeps));

        assert_eq!(remembered(&events, "gamma/multi"), None);
    }

    #[tokio::test]
    async fn resuming_on_a_model_that_withdrew_its_remembered_level_records_the_removal() {
        let cwd = std::env::temp_dir();
        let mut events = gamma_remembers_a_withdrawn_level().await;

        let (_session, keeps) =
            resume_effort_session(effort_settings(&cwd, "gamma/multi"), events.clone());
        events.extend(committed(&keeps));

        assert_eq!(remembered(&events, "gamma/multi"), None);
    }

    #[tokio::test]
    async fn levels_chosen_before_the_first_message_survive_for_every_model() {
        let cwd = std::env::temp_dir();
        for chosen_on_gamma in [Some("low"), None] {
            let keeps = Keeps::default();
            let set = effort_settings(&cwd, "alpha/keep");
            let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
            session
                .set_reasoning(Some("high"))
                .expect("high is supported");
            session
                .set_model("gamma/multi")
                .await
                .expect("the switch resolves");
            if chosen_on_gamma.is_some() {
                session
                    .set_reasoning(chosen_on_gamma)
                    .expect("low is supported");
            }
            assert!(keeps.events().is_empty(), "nothing is sealed yet");

            let _ = session.send("hello", &CancellationToken::new()).await;
            let events = committed(&keeps);

            assert_eq!(remembered(&events, "alpha/keep").as_deref(), Some("high"));
            assert_eq!(
                remembered(&events, "gamma/multi").as_deref(),
                chosen_on_gamma
            );
            let stored = crate::fold::fold(events).session.expect("a session");
            assert_eq!(
                stored.model, "multi",
                "the session ends on the chosen model"
            );
            assert_eq!(
                stored
                    .reasoning_effort
                    .as_ref()
                    .map(|effort| effort.as_str()),
                chosen_on_gamma
            );
        }
    }

    #[tokio::test]
    async fn a_switch_is_refused_when_the_target_provider_cannot_carry_its_level() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let set = effort_settings(&cwd, "alpha/keep");
        let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
        let _ = session.send("hello", &CancellationToken::new()).await;
        let before = committed(&keeps).len();

        let error = session
            .set_model("delta/refusing")
            .await
            .expect_err("the provider cannot carry the target's default");

        assert!(error.to_string().contains("cannot carry"), "{error}");
        assert_eq!(committed(&keeps).len(), before, "nothing is recorded");
        assert_eq!(session.reasoning_info().supported, ["low", "high"]);
    }

    /// A `model.request` hook can change the effort the request asks for, but not
    /// past what the model declares: the round fails before anything is recorded
    /// as sent or asked of the provider.
    #[tokio::test]
    async fn a_hook_cannot_smuggle_an_unsupported_effort_into_a_request() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("never asked", FinishReason::STOP)]);
        let hooks = vec![pointed(
            "smuggler",
            servo_agent_sdk::HookPoint::ModelRequest,
            |event: &mut servo_agent_sdk::HookEvent<'_>| {
                let servo_agent_sdk::HookEvent::ModelRequest { request } = event else {
                    panic!("asked at another point");
                };
                request.reasoning_effort =
                    Some(servo_agent_sdk::ReasoningEffort::parse("max").expect("a valid level"));
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        )];
        let mut set = settings(&cwd);
        set.reasoning = reasoning_profile(None, &["low", "high"]);
        set.hooks = hooks;
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
        let error = session
            .send("hello", &CancellationToken::new())
            .await
            .expect_err("an unsupported effort is refused");
        let said = error.to_string();
        assert!(said.contains("`max`"), "it names the effort: {said}");
        assert!(
            said.contains("supported: low, high"),
            "it names the supported levels: {said}"
        );
        assert!(
            committed_of(&keeps, on_request).is_empty(),
            "the refused request was not recorded"
        );
        assert!(
            committed_of(&keeps, |payload| matches!(
                payload,
                servo_agent_sdk::EventPayload::ModelResponse { .. }
            ))
            .is_empty(),
            "the provider never answered"
        );
    }

    fn marked_by(profile_mode: crate::config::CacheMode) -> SessionSettings {
        let mut set = settings(&std::env::temp_dir());
        set.reasoning.caching = profile_mode;
        set
    }

    fn recorded_markers(keeps: &Keeps) -> Vec<bool> {
        committed_of(keeps, on_request)
            .into_iter()
            .map(|payload| match payload {
                servo_agent_sdk::EventPayload::ModelRequest { cache_markers, .. } => cache_markers,
                other => panic!("a request was expected: {other:?}"),
            })
            .collect()
    }

    /// The mode the model's profile declares decides whether the request is marked,
    /// and the record keeps the fact so the bytes can be built again.
    #[tokio::test]
    async fn a_model_declared_as_marked_is_asked_with_markers_and_the_record_says_so() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut session = session_with_settings(
            &cwd,
            &keeps,
            marked_by(crate::config::CacheMode::Markers),
            provider.clone(),
        );
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");
        assert!(provider.asked()[0].cache_markers);
        assert_eq!(recorded_markers(&keeps), [true]);
    }

    #[tokio::test]
    async fn the_prefix_and_none_modes_ask_without_markers() {
        for mode in [
            crate::config::CacheMode::Prefix,
            crate::config::CacheMode::None,
        ] {
            let cwd = std::env::temp_dir();
            let keeps = Keeps::default();
            let provider = Plays::new([saying("ok", FinishReason::STOP)]);
            let mut session =
                session_with_settings(&cwd, &keeps, marked_by(mode), provider.clone());
            session
                .send("hello", &CancellationToken::new())
                .await
                .expect("the turn runs");
            assert!(!provider.asked()[0].cache_markers, "{mode:?}");
            assert_eq!(recorded_markers(&keeps), [false], "{mode:?}");
        }
    }

    /// A profile that speaks the developer role and sends a seed and a response
    /// format, as the config resolves one for such a model.
    fn developer_profile() -> crate::config::ReasoningProfile {
        let mut profile = crate::config::ReasoningProfile::default();
        profile.dialect.system_role = servo_agent_sdk::SystemRole::Developer;
        profile.dialect.reasoning_echo = servo_agent_sdk::ReasoningEcho::ReasoningDetails;
        profile.dialect.strict_tools = true;
        profile.request = serde_json::json!({
            "seed": 7,
            "response_format": {"type": "json_object"}
        })
        .as_object()
        .cloned()
        .expect("an object");
        profile
    }

    fn recorded_requests(keeps: &Keeps) -> Vec<servo_agent_sdk::EventPayload> {
        committed_of(keeps, on_request)
    }

    /// The dialect and the knobs a model's profile resolves ride the request, and
    /// the record keeps both, so a replay builds the same bytes without the config.
    #[tokio::test]
    async fn a_round_sends_the_profiles_dialect_and_knobs_and_the_record_keeps_them() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.reasoning = developer_profile();
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let asked = &provider.asked()[0];
        assert_eq!(asked.dialect, developer_profile().dialect);
        assert_eq!(asked.params["seed"], 7);
        assert_eq!(asked.params["response_format"]["type"], "json_object");
        let [
            servo_agent_sdk::EventPayload::ModelRequest {
                dialect, params, ..
            },
        ] = &recorded_requests(&keeps)[..]
        else {
            panic!("one request was recorded");
        };
        assert_eq!(*dialect, developer_profile().dialect);
        assert_eq!(params["seed"], 7);
    }

    /// The record keeps the `null`, so a replay leaves the format out as the
    /// live request did. It stands over a value the session set for itself.
    #[tokio::test]
    async fn a_session_that_omits_the_response_format_records_a_null_for_it() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.params = serde_json::json!({"response_format": {"type": "text"}})
            .as_object()
            .cloned()
            .expect("an object");
        set.reasoning = developer_profile();
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
        session.omit_response_format();

        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let null = Some(&serde_json::Value::Null);
        assert_eq!(provider.asked()[0].params.get("response_format"), null);
        let [servo_agent_sdk::EventPayload::ModelRequest { params, .. }] =
            &recorded_requests(&keeps)[..]
        else {
            panic!("one request was recorded");
        };
        assert_eq!(params.get("response_format"), null);
    }

    /// A profile with both tool knobs set, `choice` being the `tool_choice`.
    fn tool_knob_profile(choice: &str) -> crate::config::ReasoningProfile {
        let mut profile = developer_profile();
        profile
            .request
            .insert("tool_choice".to_owned(), choice.into());
        profile
            .request
            .insert("parallel_tool_calls".to_owned(), false.into());
        profile
    }

    /// The params one round of a session with `profile` sends, after `tune`.
    async fn params_sent_by(
        profile: crate::config::ReasoningProfile,
        tune: fn(&mut Session),
    ) -> serde_json::Map<String, serde_json::Value> {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.reasoning = profile;
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
        tune(&mut session);
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");
        provider.asked()[0].params.clone()
    }

    #[tokio::test]
    async fn a_session_that_offers_no_tool_sends_no_tool_knob_and_keeps_the_others() {
        let sent = params_sent_by(tool_knob_profile("auto"), |_| {}).await;
        assert_eq!(sent["tool_choice"], "auto", "with tools, both go");
        assert_eq!(sent["parallel_tool_calls"], false);

        let sent = params_sent_by(tool_knob_profile("auto"), Session::disable_tools).await;
        assert!(!sent.contains_key("tool_choice"), "{sent:?}");
        assert!(!sent.contains_key("parallel_tool_calls"), "{sent:?}");
        assert_eq!(sent["seed"], 7, "a knob that needs no tool stays");
        assert_eq!(
            sent["response_format"]["type"], "json_object",
            "a person's own session without tools keeps the format it asked for"
        );
    }

    /// The params one round sends when a `model.request` hook empties the tool
    /// list and then does `also`, with what the record kept of them.
    async fn params_after_a_hook_cleared_the_tools(
        choice: &str,
        also: fn(&mut serde_json::Map<String, serde_json::Value>),
    ) -> (
        serde_json::Map<String, serde_json::Value>,
        serde_json::Map<String, serde_json::Value>,
    ) {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.reasoning = tool_knob_profile(choice);
        set.hooks = vec![pointed(
            "disarm",
            servo_agent_sdk::HookPoint::ModelRequest,
            move |event: &mut servo_agent_sdk::HookEvent<'_>| {
                let servo_agent_sdk::HookEvent::ModelRequest { request } = event else {
                    panic!("asked at another point");
                };
                request.tools.clear();
                also(&mut request.params);
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        )];
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");
        let [servo_agent_sdk::EventPayload::ModelRequest { params, .. }] =
            &recorded_requests(&keeps)[..]
        else {
            panic!("one request was recorded");
        };
        (provider.asked()[0].params.clone(), params.clone())
    }

    /// The profile's knobs are decided before the hooks run, so a hook that
    /// leaves no tool takes them off too: an endpoint rejects them alone.
    #[tokio::test]
    async fn a_hook_that_clears_the_tools_takes_the_tool_knobs_with_them() {
        for choice in ["auto", "required"] {
            let (sent, recorded) = params_after_a_hook_cleared_the_tools(choice, |_| {}).await;
            for params in [&sent, &recorded] {
                assert!(!params.contains_key("tool_choice"), "{params:?}");
                assert!(!params.contains_key("parallel_tool_calls"), "{params:?}");
                assert_eq!(params["seed"], 7, "a knob that needs no tool stays");
            }
        }
    }

    #[tokio::test]
    async fn a_tool_knob_the_clearing_hook_set_itself_stays() {
        let (sent, recorded) = params_after_a_hook_cleared_the_tools("auto", |params| {
            params.insert("tool_choice".to_owned(), "none".into());
        })
        .await;
        for params in [&sent, &recorded] {
            assert_eq!(params["tool_choice"], "none", "{params:?}");
            assert!(!params.contains_key("parallel_tool_calls"), "{params:?}");
        }
    }

    #[tokio::test]
    async fn a_session_that_refuses_every_call_never_forces_one() {
        let sent = params_sent_by(tool_knob_profile("required"), |_| {}).await;
        assert_eq!(sent["tool_choice"], "required", "a session that runs calls");

        let sent = params_sent_by(tool_knob_profile("required"), Session::refuse_tools).await;
        assert!(!sent.contains_key("tool_choice"), "{sent:?}");
        assert_eq!(sent["parallel_tool_calls"], false);

        let sent = params_sent_by(tool_knob_profile("none"), Session::refuse_tools).await;
        assert_eq!(sent["tool_choice"], "none", "only a forced call is dropped");
    }

    /// A call forced on every round would never let a turn end: only the request
    /// that opens the turn forces one, a retry of it included, and the record of
    /// each request says what it carried.
    #[tokio::test]
    async fn a_forced_call_is_asked_only_by_the_request_that_opens_a_turn() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            vec![Err(super::Error::Connect("no route".to_owned()))],
            running("true"),
            saying("done", FinishReason::STOP),
            saying("again", FinishReason::STOP),
        ]);
        let mut set = settings(&cwd);
        set.reasoning = tool_knob_profile("required");
        set.retry = crate::retry::RetryPolicy::immediate();
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("the turn ends");
        session
            .send("second", &CancellationToken::new())
            .await
            .expect("the turn ends");

        let sent: Vec<Option<String>> = provider
            .asked()
            .iter()
            .map(|request| {
                request
                    .params
                    .get("tool_choice")
                    .map(|choice| choice.as_str().expect("a string").to_owned())
            })
            .collect();
        let forced = Some("required".to_owned());
        assert_eq!(
            sent,
            [forced.clone(), forced.clone(), None, forced],
            "the opening request, its retry, the round after the call, the next turn"
        );
        assert_eq!(
            provider.asked()[2].params["parallel_tool_calls"],
            false,
            "only the forced call is left out of a later round"
        );
        let recorded: Vec<bool> = recorded_requests(&keeps)
            .iter()
            .map(|payload| {
                matches!(payload, servo_agent_sdk::EventPayload::ModelRequest { params, .. }
                    if params.contains_key("tool_choice"))
            })
            .collect();
        assert_eq!(recorded, [true, true, false, true]);
    }

    /// `auto` and `none` do not keep a turn from ending, so every round sends them.
    #[tokio::test]
    async fn a_choice_that_forces_nothing_is_sent_on_every_round_of_a_turn() {
        for choice in ["auto", "none"] {
            let cwd = std::env::temp_dir();
            let keeps = Keeps::default();
            let provider = Plays::new([running("true"), saying("done", FinishReason::STOP)]);
            let mut set = settings(&cwd);
            set.reasoning = tool_knob_profile(choice);
            let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

            session
                .send("go", &CancellationToken::new())
                .await
                .expect("the turn ends");

            let asked = provider.asked();
            assert_eq!(asked[0].params["tool_choice"], choice);
            assert_eq!(asked[1].params["tool_choice"], choice);
        }
    }

    #[tokio::test]
    async fn a_model_with_no_capabilities_sends_the_default_dialect_and_no_extra_params() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.params = serde_json::json!({"stream": true})
            .as_object()
            .cloned()
            .expect("an object");
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let asked = &provider.asked()[0];
        assert!(asked.dialect.is_default());
        assert_eq!(
            serde_json::Value::Object(asked.params.clone()),
            serde_json::json!({"stream": true})
        );
    }

    /// A key the session already set is the session's: a knob fills a gap and never
    /// replaces `stream` or anything else a caller chose.
    #[tokio::test]
    async fn a_knob_never_replaces_a_param_the_session_already_set() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.params = serde_json::json!({"seed": 1, "stream": true})
            .as_object()
            .cloned()
            .expect("an object");
        set.reasoning = developer_profile();
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let params = &provider.asked()[0].params;
        assert_eq!(params["seed"], 1, "the session's own value stands");
        assert_eq!(params["stream"], true);
        assert_eq!(
            params["response_format"]["type"], "json_object",
            "the gap is filled"
        );
    }

    /// Both resolvers hand a session a whole profile, so a switch and a reload each
    /// replace the dialect and the knobs together with the rest of it.
    #[derive(Debug)]
    struct DialectModels(Arc<Plays>);

    impl super::Providers for DialectModels {
        fn resolve(
            &self,
            spec: &str,
        ) -> super::Result<(
            Arc<dyn Provider>,
            super::ModelChoice,
            crate::config::ReasoningProfile,
        )> {
            let (provider, model) = spec.split_once('/').expect("provider/model");
            let profile = match spec {
                "dev/model" => developer_profile(),
                _ => crate::config::ReasoningProfile::default(),
            };
            let served: Arc<dyn Provider> = self.0.clone();
            Ok((
                served,
                super::ModelChoice {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                    api: "chat_completions".to_owned(),
                },
                profile,
            ))
        }
    }

    #[tokio::test]
    async fn a_model_switch_takes_the_new_models_dialect_and_knobs_and_drops_the_old_ones() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            saying("one", FinishReason::STOP),
            saying("two", FinishReason::STOP),
        ]);
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(DialectModels(provider.clone())));
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

        session
            .set_model("dev/model")
            .await
            .expect("the switch resolves");
        session
            .send("first", &CancellationToken::new())
            .await
            .expect("the turn runs");
        session
            .set_model("plain/model")
            .await
            .expect("the switch resolves");
        session
            .send("second", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let asked = provider.asked();
        assert_eq!(asked[0].dialect, developer_profile().dialect);
        assert_eq!(asked[0].params["seed"], 7);
        assert!(asked[1].dialect.is_default(), "the old dialect is gone");
        assert!(
            !asked[1].params.contains_key("seed"),
            "and so are its knobs"
        );
    }

    #[tokio::test]
    async fn a_reload_takes_the_reloaded_models_dialect_and_knobs() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut session = reloading_to(cwd.path(), &keeps, developer_profile(), provider.clone());

        session.reload().await.expect("the reload succeeds");
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let asked = &provider.asked()[0];
        assert_eq!(asked.dialect, developer_profile().dialect);
        assert_eq!(asked.params["seed"], 7);
    }

    /// What is recorded is what was sent: a `model.request` hook that turns the
    /// markers off leaves a record without them, or a replay would add them back.
    #[tokio::test]
    async fn a_hook_that_turns_markers_off_leaves_a_record_that_says_they_were_off() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut set = marked_by(crate::config::CacheMode::Markers);
        set.hooks = vec![pointed(
            "unmarker",
            servo_agent_sdk::HookPoint::ModelRequest,
            |event: &mut servo_agent_sdk::HookEvent<'_>| {
                let servo_agent_sdk::HookEvent::ModelRequest { request } = event else {
                    panic!("asked at another point");
                };
                request.cache_markers = false;
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        )];
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");
        assert!(!provider.asked()[0].cache_markers);
        assert_eq!(recorded_markers(&keeps), [false]);
    }

    /// A `model.request` hook that asks for a level the model declares still
    /// cannot make the provider carry it: its refusal ends the round before the
    /// request is recorded or the provider is asked.
    #[tokio::test]
    async fn a_hook_cannot_exceed_what_the_provider_can_carry_for_an_effort() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let hooks = vec![pointed(
            "smuggler",
            servo_agent_sdk::HookPoint::ModelRequest,
            |event: &mut servo_agent_sdk::HookEvent<'_>| {
                let servo_agent_sdk::HookEvent::ModelRequest { request } = event else {
                    panic!("asked at another point");
                };
                request.reasoning_effort =
                    Some(servo_agent_sdk::ReasoningEffort::parse("low").expect("a valid level"));
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        )];
        let mut set = settings(&cwd);
        set.reasoning = reasoning_profile(None, &["low", "high"]);
        set.hooks = hooks;
        let mut session =
            session_with_settings(&cwd, &keeps, set, Arc::new(RefusingEffortProvider));
        let error = session
            .send("hello", &CancellationToken::new())
            .await
            .expect_err("the provider refuses to carry the effort");
        let said = error.to_string();
        assert!(
            said.contains("this provider cannot carry reasoning effort `low`"),
            "{said}"
        );
        assert!(
            committed_of(&keeps, on_request).is_empty(),
            "the refused request was not recorded"
        );
    }

    /// A sink that holds the first write it is handed until the test lets it go,
    /// keeping every write in the order the log would have them.
    ///
    /// The first write is always the session's record, because nothing else can
    /// be committed before it, so holding it open is holding the record settling.
    struct HeldFirst {
        payloads: Mutex<Vec<servo_agent_sdk::EventPayload>>,
        entered: std::sync::mpsc::Sender<()>,
        held: Mutex<std::sync::mpsc::Receiver<()>>,
        started: std::sync::atomic::AtomicBool,
    }

    impl HeldFirst {
        fn new() -> (
            Arc<Self>,
            std::sync::mpsc::Receiver<()>,
            std::sync::mpsc::Sender<()>,
        ) {
            let (entered, entered_rx) = std::sync::mpsc::channel();
            let (release, held) = std::sync::mpsc::channel();
            let log = Arc::new(Self {
                payloads: Mutex::new(Vec::new()),
                entered,
                held: Mutex::new(held),
                started: std::sync::atomic::AtomicBool::new(false),
            });
            (log, entered_rx, release)
        }

        fn payloads(&self) -> Vec<servo_agent_sdk::EventPayload> {
            self.payloads
                .lock()
                .expect("the test does not poison its own lock")
                .clone()
        }
    }

    impl crate::EventSink for HeldFirst {
        fn write(&self, event: servo_agent_sdk::Event) -> std::io::Result<()> {
            if !self.started.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let _ = self.entered.send(());
                if let Ok(held) = self.held.lock() {
                    let _ = held.recv();
                }
            }
            self.payloads
                .lock()
                .expect("the test does not poison its own lock")
                .push(event.payload);
            Ok(())
        }
    }

    /// The first turn writes the record from the session and a spawn writes it
    /// from the handle a command holds. Whichever gets there first settles the
    /// record, and the other waits for that write to land before appending:
    /// a log whose first record is a child is a log no fold can read.
    #[test]
    fn an_owner_that_did_not_write_the_record_waits_for_the_one_that_did() {
        let cwd = std::env::temp_dir();
        let (log, entered, release) = HeldFirst::new();
        let session = started(settings(&cwd), &cwd, log.clone());
        let identity = session.identity();

        let first = {
            let identity = identity.clone();
            let emitter = Emitter::new(log.clone());
            std::thread::spawn(move || identity.ensure_created(&emitter))
        };
        entered
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the first owner reached the log");

        let (done, done_rx) = std::sync::mpsc::channel();
        let second = {
            let identity = identity.clone();
            let emitter = Emitter::new(log.clone());
            std::thread::spawn(move || {
                let named = identity.ensure_created(&emitter);
                // What spawning a child commits the moment it is told the log
                // names the session.
                if named {
                    emitter.commit(servo_agent_sdk::EventPayload::ChildSpawned {
                        child_id: "sess_child".into(),
                        kind: servo_agent_sdk::ChildKind::Child,
                        spec: serde_json::json!({}),
                    });
                }
                let _ = done.send(());
                named
            })
        };

        assert!(
            done_rx
                .recv_timeout(std::time::Duration::from_millis(250))
                .is_err(),
            "a second owner answered while the record was still being written"
        );
        release
            .send(())
            .expect("the first owner is holding the write");
        assert!(first.join().expect("the first owner finished"), "not named");
        assert!(
            second.join().expect("the second owner finished"),
            "not named"
        );

        let payloads = log.payloads();
        assert_eq!(payloads.len(), 2, "{payloads:?}");
        assert!(
            matches!(
                payloads.first(),
                Some(servo_agent_sdk::EventPayload::SessionCreated { .. })
            ),
            "the identity is not the first record: {payloads:?}"
        );
        assert!(
            matches!(
                payloads.get(1),
                Some(servo_agent_sdk::EventPayload::ChildSpawned { .. })
            ),
            "the child went in ahead of the session it belongs to: {payloads:?}"
        );
    }

    /// A switch made while the record is being written cannot precede it: it
    /// either lands in the record the commit has not read yet, or follows it as
    /// `model.changed`. A switch that slipped between the two would leave a log
    /// on the old model with nothing saying the session switched.
    #[tokio::test]
    async fn a_switch_made_while_the_record_is_written_lands_after_it() {
        let cwd = std::env::temp_dir();
        let (log, entered, release) = HeldFirst::new();
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(AnyModel {
            refuse: "nobody/none",
        }));
        let mut session = started(set, &cwd, log.clone());
        let identity = session.identity();

        let written = {
            let identity = identity.clone();
            let emitter = Emitter::new(log.clone());
            std::thread::spawn(move || identity.ensure_created(&emitter))
        };
        entered
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the record reached the log");

        // The switch waits for the write in flight, so the release has to come
        // from a thread that is not waiting for it.
        let releasing = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let _ = release.send(());
        });

        let choice = session
            .set_model("beta/other")
            .await
            .expect("the switch resolves");
        assert_eq!(choice.model, "other");
        releasing.join().expect("the releaser finished");
        assert!(written.join().expect("the record was written"), "not named");

        let payloads = log.payloads();
        match payloads.first() {
            Some(servo_agent_sdk::EventPayload::SessionCreated {
                provider, model, ..
            }) => {
                assert_eq!((provider.as_str(), model.as_str()), ("test", "test"));
            }
            other => panic!("expected the identity first, got {other:?}"),
        }
        assert!(
            matches!(
                payloads.get(1),
                Some(servo_agent_sdk::EventPayload::ModelChanged { provider, model, .. })
                    if provider == "beta" && model == "other"
            ),
            "the switch is not recorded after the record it waited for: {payloads:?}"
        );
        assert_eq!(session.model_selector(), "beta/other");
    }

    /// A provider that answers every request with one word and keeps what it was
    /// asked: a switch has to reach the request, and the request is where the
    /// transcript shows.
    #[derive(Debug, Default)]
    struct Answers {
        asked: Mutex<Vec<ModelRequest>>,
        reply: Option<String>,
    }

    impl Answers {
        fn replying(reply: &str) -> Self {
            Self {
                asked: Mutex::new(Vec::new()),
                reply: Some(reply.to_owned()),
            }
        }

        fn asked(&self) -> Vec<ModelRequest> {
            self.asked
                .lock()
                .expect("the test does not poison its own lock")
                .clone()
        }
    }

    #[async_trait]
    impl Provider for Answers {
        fn id(&self) -> &str {
            "chat_completions"
        }

        fn encode(&self, req: &ModelRequest) -> super::Result<WireRequest> {
            self.asked
                .lock()
                .expect("the test does not poison its own lock")
                .push(req.clone());
            Ok(WireRequest {
                body: b"{}".to_vec(),
            })
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            let text = self.reply.clone().unwrap_or_else(|| "ok".to_owned());
            Ok(Box::pin(futures::stream::iter(vec![
                Ok(ModelDelta::Text { text }),
                Ok(ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::STOP),
                    usage: Usage::default(),
                }),
            ])))
        }
    }

    /// Two endpoints, each with its own answerer.
    #[derive(Debug)]
    struct TwoModels {
        alpha: Arc<Answers>,
        beta: Arc<Answers>,
    }

    impl super::Providers for TwoModels {
        fn resolve(
            &self,
            spec: &str,
        ) -> super::Result<(
            Arc<dyn Provider>,
            super::ModelChoice,
            super::ReasoningProfile,
        )> {
            let (provider, model) = spec
                .split_once('/')
                .expect("a test names a model as provider/model");
            let serving: Arc<Answers> = match provider {
                "alpha" => self.alpha.clone(),
                "beta" => self.beta.clone(),
                other => {
                    return Err(servo_agent_sdk::Error::Invalid(format!(
                        "no endpoint named `{other}`"
                    )));
                }
            };
            Ok((
                serving,
                super::ModelChoice {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                    api: "chat_completions".to_owned(),
                },
                crate::config::ReasoningProfile::default(),
            ))
        }

        fn redaction_values(&self, spec: &str) -> Vec<String> {
            if spec.starts_with("beta/") {
                vec!["provider-secret".to_owned()]
            } else {
                Vec::new()
            }
        }
    }

    /// The switch is not only recorded: the next turn is encoded and sent by the
    /// endpoint that was switched to, and it is shown the transcript the other one
    /// built.
    #[tokio::test]
    async fn the_next_turn_asks_the_model_the_session_switched_to() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let alpha = Arc::new(Answers::default());
        let beta = Arc::new(Answers::default());
        let mut set = settings(&cwd);
        set.provider = "alpha".to_owned();
        set.model = "one".to_owned();
        set.providers = Some(Arc::new(TwoModels {
            alpha: alpha.clone(),
            beta: beta.clone(),
        }));
        let mut session = Session::start(
            set,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::clone(&alpha) as Arc<dyn Provider>,
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("the first turn runs");
        session
            .set_model("beta/two")
            .await
            .expect("the switch resolves");
        session
            .send("second", &CancellationToken::new())
            .await
            .expect("the second turn runs");

        assert_eq!(alpha.asked().len(), 1, "the old model was asked again");
        let asked = beta.asked();
        assert_eq!(asked.len(), 1, "the new model was not asked exactly once");
        let said: Vec<String> = asked[0]
            .messages
            .iter()
            .map(|message| message.text().to_owned())
            .collect();
        for expected in ["first", "ok", "second"] {
            assert!(
                said.iter().any(|text| text == expected),
                "{expected} is missing: {said:?}"
            );
        }

        let asked_by: Vec<(String, String)> = keeps
            .events()
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::ModelRequest {
                    provider, model, ..
                } => Some((provider, model)),
                _ => None,
            })
            .collect();
        assert_eq!(
            asked_by,
            vec![
                ("alpha".to_owned(), "one".to_owned()),
                ("beta".to_owned(), "two".to_owned())
            ],
            "the log does not say which model was asked for which turn"
        );
    }

    /// A switch resolves the new provider's credentials from the host and seeds
    /// them into the session's redaction boundary, so a reply containing one is
    /// scrubbed even though startup never saw it.
    #[tokio::test]
    async fn a_model_switch_seeds_redaction_with_the_new_providers_credentials() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let alpha = Arc::new(Answers::default());
        let beta = Arc::new(Answers::replying("key is provider-secret"));
        let mut set = settings(&cwd);
        set.provider = "alpha".to_owned();
        set.model = "one".to_owned();
        set.providers = Some(Arc::new(TwoModels {
            alpha: alpha.clone(),
            beta: beta.clone(),
        }));
        let mut session = Session::start(
            set,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::clone(&alpha) as Arc<dyn Provider>,
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );
        session.set_redaction(test_redaction());
        session
            .set_model("beta/two")
            .await
            .expect("the switch resolves");
        session
            .send("ask", &CancellationToken::new())
            .await
            .expect("the switched turn runs");

        let events = serde_json::to_string(&keeps.events()).expect("the events serialize");
        assert!(events.contains("[redacted]"), "{events}");
        assert!(!events.contains("provider-secret"), "{events}");
        let transcript = serde_json::to_string(
            &session
                .transcript
                .iter()
                .map(|(_, message)| message.clone())
                .collect::<Vec<_>>(),
        )
        .expect("the transcript serializes");
        assert!(!transcript.contains("provider-secret"), "{transcript}");
    }

    #[tokio::test]
    async fn a_provider_prepare_failure_is_redacted_before_the_first_round() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::failing_to_prepare([], "provider-secret was refused");
        let mut session = session_with(&cwd, &keeps, provider.clone());
        session.set_redaction(test_redaction().with_seeds(["provider-secret"]));

        let error = session
            .send("hello", &CancellationToken::new())
            .await
            .expect_err("the provider could not prepare");

        assert!(error.to_string().contains("[redacted]"), "{error}");
        assert!(!error.to_string().contains("provider-secret"), "{error}");
        assert_eq!(
            provider.prepares(),
            1,
            "a failed preparation is not retried in the same turn"
        );
        assert!(
            provider.asked().is_empty(),
            "nothing is encoded before preparation succeeds"
        );
        let events = committed(&keeps);
        let users = events
            .iter()
            .filter(|event| {
                matches!(
                    event.payload,
                    servo_agent_sdk::EventPayload::UserMessage { .. }
                )
            })
            .count();
        assert_eq!(users, 1, "the input the person sent is kept: {events:?}");
        let errors = events
            .iter()
            .filter_map(|event| match &event.payload {
                servo_agent_sdk::EventPayload::ModelError { message, .. } => Some(message.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(errors.len(), 1, "{events:?}");
        assert!(errors[0].contains("[redacted]"), "{errors:?}");
        assert!(!errors[0].contains("provider-secret"), "{errors:?}");
        assert!(
            matches!(
                events.last().map(|event| &event.payload),
                Some(servo_agent_sdk::EventPayload::TurnFinished {
                    reason: servo_agent_sdk::TurnReason::Error,
                    ..
                })
            ),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn cancelling_while_the_provider_prepares_leaves_no_user_message() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::gated([vec![Ok(ModelDelta::Text {
            text: "never sent".to_owned(),
        })]]);
        let mut session = session_with(&cwd, &keeps, provider.clone());
        let cancel = CancellationToken::new();
        let mut sending = Box::pin(session.send("hello", &cancel));

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::select! {
                result = &mut sending => panic!("the turn finished during preparation: {result:?}"),
                () = async {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    cancel.cancel();
                } => {}
            }
            sending.await
        })
        .await
        .expect("cancellation unblocked the turn")
        .expect("a cancelled turn is still a completed turn");

        assert_eq!(provider.prepares(), 1);
        assert!(
            provider.asked().is_empty(),
            "nothing is encoded after cancellation"
        );
        let events = committed(&keeps);
        assert!(
            !events.iter().any(|event| matches!(
                event.payload,
                servo_agent_sdk::EventPayload::UserMessage { .. }
            )),
            "{events:?}"
        );
        assert!(
            matches!(
                events.last().map(|event| &event.payload),
                Some(servo_agent_sdk::EventPayload::TurnFinished {
                    reason: servo_agent_sdk::TurnReason::Interrupted,
                    ..
                })
            ),
            "{events:?}"
        );
    }

    /// Asking for the model already in use is not a change, so it costs no event
    /// and no new provider.
    #[tokio::test]
    async fn switching_to_the_model_in_use_commits_nothing() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(AnyModel {
            refuse: "nobody/none",
        }));
        let mut session = Session::start(
            set,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );
        let before = keeps.events().len();

        session
            .set_model("test/test")
            .await
            .expect("the model is the one in use");

        assert_eq!(keeps.events().len(), before);
    }

    /// A pre-switch hook vetoes the switch before anything changes, and the
    /// post-switch hook never sees a switch that did not happen.
    #[tokio::test]
    async fn pre_model_switch_hook_blocks_before_commit_and_skips_post() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let post_fired = Arc::new(Mutex::new(false));
        let seen_post = Arc::clone(&post_fired);
        let mut set = settings(cwd.path());
        set.providers = Some(Arc::new(AnyModel {
            refuse: "nobody/none",
        }));
        set.reasoning_effort = Some("high".parse().expect("a level"));
        set.hooks = vec![
            pointed(
                "gate",
                servo_agent_sdk::HookPoint::PreModelSwitch,
                |_: &mut servo_agent_sdk::HookEvent<'_>| {
                    Ok(servo_agent_sdk::HookOutcome::Block {
                        reason: "beta is not available".to_owned(),
                    })
                },
            ),
            pointed(
                "observer",
                servo_agent_sdk::HookPoint::PostModelSwitch,
                move |_: &mut servo_agent_sdk::HookEvent<'_>| {
                    *seen_post.lock().unwrap() = true;
                    Ok(servo_agent_sdk::HookOutcome::Continue)
                },
            ),
        ];
        let mut session = session_with_settings(cwd.path(), &keeps, set, Arc::new(UnusedProvider));
        session.ensure_created();

        let error = session
            .set_model("beta/other")
            .await
            .expect_err("the gate refuses the switch");

        assert!(
            error.to_string().contains("beta is not available"),
            "{error}"
        );
        assert_eq!(session.model_selector(), "test/test");
        assert_eq!(
            session.settings.reasoning_effort,
            Some("high".parse().expect("a level"))
        );
        assert!(!*post_fired.lock().unwrap());
        let events = serde_json::to_string(&keeps.events()).expect("the events serialize");
        assert!(!events.contains("model.changed"), "{events}");
    }

    /// The switch hooks see the old and new models, whether reasoning moved, and
    /// `post_model_switch` runs only after the switch is committed.
    #[tokio::test]
    async fn model_switch_hooks_see_the_switch_and_post_runs_after_commit() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let seen: Arc<
            Mutex<
                Vec<(
                    servo_agent_sdk::HookPoint,
                    servo_agent_sdk::HookPayload,
                    usize,
                )>,
            >,
        > = Arc::new(Mutex::new(Vec::new()));
        let record = |point: servo_agent_sdk::HookPoint,
                      seen: Arc<
            Mutex<
                Vec<(
                    servo_agent_sdk::HookPoint,
                    servo_agent_sdk::HookPayload,
                    usize,
                )>,
            >,
        >,
                      keeps: Keeps| {
            move |event: &mut servo_agent_sdk::HookEvent<'_>| {
                let servo_agent_sdk::HookEvent::Observed { payload } = event else {
                    panic!("asked at an observed point");
                };
                let committed = keeps
                    .events()
                    .iter()
                    .filter(|event| {
                        matches!(
                            event.payload,
                            servo_agent_sdk::EventPayload::ModelChanged { .. }
                        )
                    })
                    .count();
                seen.lock()
                    .unwrap()
                    .push((point, (*payload).clone(), committed));
                Ok(servo_agent_sdk::HookOutcome::Continue)
            }
        };
        let mut set = settings(cwd.path());
        set.providers = Some(Arc::new(AnyModel {
            refuse: "nobody/none",
        }));
        set.reasoning_effort = Some("high".parse().expect("a level"));
        set.hooks = vec![
            pointed(
                "pre",
                servo_agent_sdk::HookPoint::PreModelSwitch,
                record(
                    servo_agent_sdk::HookPoint::PreModelSwitch,
                    Arc::clone(&seen),
                    keeps.clone(),
                ),
            ),
            pointed(
                "post",
                servo_agent_sdk::HookPoint::PostModelSwitch,
                record(
                    servo_agent_sdk::HookPoint::PostModelSwitch,
                    Arc::clone(&seen),
                    keeps.clone(),
                ),
            ),
        ];
        let mut session = session_with_settings(cwd.path(), &keeps, set, Arc::new(UnusedProvider));
        let cancel = CancellationToken::new();
        let _ = session.send("hello", &cancel).await;

        session
            .set_model("beta/other")
            .await
            .expect("the switch resolves");

        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "the pre and post hooks both ran");
        let (pre_point, pre, committed_before) = &seen[0];
        assert_eq!(*pre_point, servo_agent_sdk::HookPoint::PreModelSwitch);
        assert_eq!(*committed_before, 0, "pre runs before the commit");
        assert_eq!(
            pre.from
                .as_ref()
                .and_then(|value| value["provider"].as_str()),
            Some("test")
        );
        assert_eq!(
            pre.from.as_ref().and_then(|value| value["model"].as_str()),
            Some("test")
        );
        assert_eq!(
            pre.to.as_ref().and_then(|value| value["provider"].as_str()),
            Some("beta")
        );
        assert_eq!(
            pre.to.as_ref().and_then(|value| value["model"].as_str()),
            Some("other")
        );
        assert_eq!(pre.reasoning_changed, Some(true));
        let (post_point, post, committed_after) = &seen[1];
        assert_eq!(*post_point, servo_agent_sdk::HookPoint::PostModelSwitch);
        assert_eq!(*committed_after, 1, "post runs after the commit");
        assert_eq!(post.from, pre.from);
        assert_eq!(post.to, pre.to);
        assert_eq!(post.reasoning_changed, Some(true));
    }

    /// Switching to the model already in use is not a switch, so neither hook
    /// runs.
    #[tokio::test]
    async fn a_no_op_model_switch_fires_no_model_switch_hooks() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let fired = Arc::new(Mutex::new(Vec::new()));
        let record = |point: servo_agent_sdk::HookPoint,
                      fired: Arc<Mutex<Vec<servo_agent_sdk::HookPoint>>>| {
            move |_: &mut servo_agent_sdk::HookEvent<'_>| {
                fired.lock().unwrap().push(point);
                Ok(servo_agent_sdk::HookOutcome::Continue)
            }
        };
        let mut set = settings(cwd.path());
        set.providers = Some(Arc::new(AnyModel {
            refuse: "nobody/none",
        }));
        set.hooks = vec![
            pointed(
                "pre",
                servo_agent_sdk::HookPoint::PreModelSwitch,
                record(
                    servo_agent_sdk::HookPoint::PreModelSwitch,
                    Arc::clone(&fired),
                ),
            ),
            pointed(
                "post",
                servo_agent_sdk::HookPoint::PostModelSwitch,
                record(
                    servo_agent_sdk::HookPoint::PostModelSwitch,
                    Arc::clone(&fired),
                ),
            ),
        ];
        let mut session = session_with_settings(cwd.path(), &keeps, set, Arc::new(UnusedProvider));

        session
            .set_model("test/test")
            .await
            .expect("the model is already in use");

        assert!(fired.lock().unwrap().is_empty());
    }

    /// A model chosen before the first message is part of `session.created`, so
    /// it is not a switch and its hooks do not run or record anything.
    #[tokio::test]
    async fn a_model_switch_before_the_first_message_fires_no_hooks() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let fired = Arc::new(Mutex::new(Vec::new()));
        let record = |point: servo_agent_sdk::HookPoint,
                      fired: Arc<Mutex<Vec<servo_agent_sdk::HookPoint>>>| {
            move |_: &mut servo_agent_sdk::HookEvent<'_>| {
                fired.lock().unwrap().push(point);
                Ok(servo_agent_sdk::HookOutcome::Continue)
            }
        };
        let mut set = settings(cwd.path());
        set.providers = Some(Arc::new(AnyModel {
            refuse: "nobody/none",
        }));
        set.hooks = vec![
            pointed(
                "pre",
                servo_agent_sdk::HookPoint::PreModelSwitch,
                record(
                    servo_agent_sdk::HookPoint::PreModelSwitch,
                    Arc::clone(&fired),
                ),
            ),
            pointed(
                "post",
                servo_agent_sdk::HookPoint::PostModelSwitch,
                record(
                    servo_agent_sdk::HookPoint::PostModelSwitch,
                    Arc::clone(&fired),
                ),
            ),
        ];
        let mut session = session_with_settings(cwd.path(), &keeps, set, Arc::new(UnusedProvider));

        session
            .set_model("beta/other")
            .await
            .expect("the switch resolves");

        assert!(fired.lock().unwrap().is_empty());
        assert!(
            keeps.events().is_empty(),
            "nothing is recorded before session.created"
        );
        assert_eq!(session.model_selector(), "beta/other");
    }

    /// A name that does not resolve leaves the session where it was: the switch
    /// fails, and the next turn still asks the model that answered the last one.
    #[tokio::test]
    async fn a_model_that_does_not_resolve_leaves_the_session_alone() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(AnyModel {
            refuse: "nobody/none",
        }));
        let mut session = Session::start(
            set,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );
        let before = keeps.events().len();

        let error = session
            .set_model("nobody/none")
            .await
            .expect_err("the name does not resolve");

        assert!(error.to_string().contains("no model named"), "{error}");
        assert_eq!(session.model_selector(), "test/test");
        assert_eq!(keeps.events().len(), before);
    }

    /// A session assembled without a model table cannot switch, and says so
    /// rather than pretending it did.
    #[tokio::test]
    async fn a_session_with_no_model_table_cannot_switch() {
        let cwd = std::env::temp_dir();
        let mut session = session(&cwd);

        let error = session
            .set_model("beta/other")
            .await
            .expect_err("there is nothing to resolve against");

        assert!(error.to_string().contains("cannot change model"), "{error}");
        assert_eq!(session.model_selector(), "test/test");
    }

    /// A switch the log could not record is not a switch: a resume would come
    /// back on the old model and say nothing about the one that was asked for.
    #[tokio::test]
    async fn a_switch_the_log_could_not_record_leaves_the_model_alone() {
        let cwd = std::env::temp_dir();
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(AnyModel {
            refuse: "nobody/none",
        }));
        let mut session = Session::start(
            set,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(FailingSink)),
        );
        let cancel = CancellationToken::new();
        let _ = session.send("hello", &cancel).await;

        let error = session
            .set_model("beta/other")
            .await
            .expect_err("the switch cannot be recorded");

        assert!(
            error
                .to_string()
                .contains("the session log could not be written"),
            "{error}"
        );
        assert_eq!(session.model_selector(), "test/test");
    }

    /// A child is named from the handle a plugin holds, and the handle cannot read
    /// the session: the selector is what makes a switch reach the children started
    /// after it.
    #[tokio::test]
    async fn a_switch_reaches_the_selector_a_child_inherits() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(AnyModel {
            refuse: "nobody/none",
        }));
        let mut session = Session::start(
            set,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );
        let selector = super::ModelSelector::new("stale/one");
        session.share_model(&selector);

        // Installing it writes what the session asks, so a switch made before it
        // was installed is not what the child inherits.
        assert_eq!(selector.get(), "test/test");

        session
            .set_model("beta/other")
            .await
            .expect("the switch resolves");

        assert_eq!(selector.get(), "beta/other");
        assert_eq!(session.shared_model().get(), "beta/other");
    }

    /// A sink that keeps everything it is handed, so a test can tell what the log
    /// holds from what a frontend was shown.
    #[derive(Default, Clone)]
    struct Keeps(Arc<std::sync::Mutex<Vec<servo_agent_sdk::Event>>>);

    impl Keeps {
        fn events(&self) -> Vec<servo_agent_sdk::Event> {
            self.0.lock().expect("no test poisons the lock").clone()
        }
    }

    impl crate::EventSink for Keeps {
        fn write(&self, event: servo_agent_sdk::Event) -> std::io::Result<()> {
            self.0.lock().expect("no test poisons the lock").push(event);
            Ok(())
        }
    }

    /// A command's output reaches a frontend as it arrives and never reaches the
    /// log: the whole output is already in the call's `tool.finished`.
    #[tokio::test]
    async fn a_command_hands_its_output_to_a_frontend_without_recording_it() {
        let keeps = Keeps::default();
        let emitter = Emitter::new(Arc::new(keeps.clone()));
        let tap = super::LiveTap {
            emitter: &emitter,
            call_id: CallId::from("call_live"),
        };

        let cwd = std::env::temp_dir();
        Shell::with_env(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(&cwd),
            Vec::new(),
        )
        .run_with(
            super::ShellCall {
                call_id: "call_live",
                command: "printf 'a\\nb\\n'",
                dir: None,
                timeout_s: Some(30),
                grant: None,
            },
            &CancellationToken::new(),
            Some(&tap),
        )
        .await
        .expect("the command runs");

        let events = keeps.events();
        let shown: String = events
            .iter()
            .filter_map(|event| match &event.payload {
                servo_agent_sdk::EventPayload::ToolOutput { call_id, data }
                    if call_id.as_str() == "call_live" =>
                {
                    Some(data.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(shown, "a\nb\n", "the output was handed over");
        assert!(
            events.iter().all(|event| !event.is_committed()),
            "nothing about a live piece is recorded"
        );
    }

    /// A blob store that refuses every write, so the turn has a failure to report.
    #[derive(Debug)]
    struct FailingBlobs;

    impl super::BlobStore for FailingBlobs {
        fn write(&self, _bytes: &[u8]) -> super::Result<servo_agent_sdk::BlobRef> {
            Err(super::Error::Other("the disk is full".to_owned()))
        }

        fn read(&self, _blob: &servo_agent_sdk::BlobRef) -> super::Result<Vec<u8>> {
            Err(super::Error::Other("the disk is full".to_owned()))
        }
    }

    /// The ref is only worth committing if the bytes landed; a store that fails
    /// has to say so rather than leave a reference nothing can resolve.
    #[test]
    fn a_reply_blob_that_cannot_be_written_is_an_error() {
        let cwd = std::env::temp_dir();
        let mut session = session(&cwd);
        session.settings.blobs = Some(Arc::new(FailingBlobs));

        let error = session
            .parsed_reply_blob_for(
                &super::Reply::default(),
                &FinishReason::new(FinishReason::STOP),
            )
            .expect_err("the store failed");
        assert!(
            error
                .to_string()
                .contains("the model reply could not be stored"),
            "{error}"
        );
    }

    /// A `model.request` hook may replace the prompt, and the record then names the
    /// hash of the text that was sent. Only that text can answer for the hash, so a
    /// store that cannot take it fails the round rather than cite bytes nothing
    /// wrote.
    #[tokio::test]
    async fn a_prompt_a_hook_rewrote_that_cannot_be_stored_is_an_error() {
        struct RewritesPrompt;

        #[async_trait]
        impl servo_agent_sdk::Hook for RewritesPrompt {
            fn point(&self) -> servo_agent_sdk::HookPoint {
                servo_agent_sdk::HookPoint::ModelRequest
            }

            async fn call(
                &self,
                event: &mut servo_agent_sdk::HookEvent<'_>,
                _ctx: &servo_agent_sdk::SessionCtx,
            ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
                let servo_agent_sdk::HookEvent::ModelRequest { request } = event else {
                    panic!("asked at another point");
                };
                request.system_prompt = "a prompt a hook wrote".to_owned();
                Ok(servo_agent_sdk::HookOutcome::Continue)
            }
        }

        let cwd = std::env::temp_dir();
        // The chain is built when the session starts, so the hook has to be in the
        // settings it starts with.
        let mut session = Session::start(
            SessionSettings {
                blobs: Some(Arc::new(FailingBlobs)),
                hooks: vec![servo_agent_sdk::RegisteredHook::new(
                    "guard",
                    Arc::new(RewritesPrompt),
                )],
                ..settings(&cwd)
            },
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(DiscardEvents)),
        );

        let error = session
            .send("say hi", &CancellationToken::new())
            .await
            .expect_err("the store failed");
        assert!(
            error
                .to_string()
                .contains("the system prompt a hook wrote could not be stored"),
            "{error}"
        );
    }

    fn call() -> ToolCall {
        ToolCall {
            call_id: CallId::from("call_1"),
            name: "bash".to_owned(),
            arguments_raw: "{}".to_owned(),
        }
    }

    /// A provider may repeat a call id within one turn, so a stored result answers
    /// one occurrence. The second occurrence still needs its own result, or the
    /// next request is a conversation the provider rejects.
    #[test]
    fn a_repeated_call_id_still_gets_one_result_per_occurrence() {
        let cwd = std::env::temp_dir();
        let mut session = session(&cwd);
        session.transcript.push((
            MsgId::from("msg_0"),
            Message::Tool {
                tool_call_id: CallId::from("call_1"),
                content: "ran".to_owned(),
            },
        ));

        session.answer_unrun_calls(&[call(), call()], false);

        let results: Vec<_> = session
            .transcript
            .iter()
            .filter_map(|(_, message)| match message {
                Message::Tool { .. } => Some(message.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(results.len(), 2, "one result per occurrence: {results:?}");
        assert_eq!(
            results[0],
            Message::Tool {
                tool_call_id: CallId::from("call_1"),
                content: "ran".to_owned(),
            }
        );
        assert!(
            matches!(&results[1], Message::Tool { content, .. } if content == "interrupted by user"),
            "{:?}",
            results[1]
        );
    }

    /// A turn can hold two replies, and the second may reuse the first's call id.
    /// The first reply's result answers the first call only: the second call was
    /// cancelled before it ran, so it needs its own interrupted result, or a
    /// finished turn keeps a call with no answer that recovery never fills.
    #[test]
    fn an_earlier_replys_result_does_not_answer_the_current_replys_call() {
        let cwd = std::env::temp_dir();
        let mut session = session(&cwd);
        session.transcript.push((
            MsgId::from("msg_0"),
            Message::Assistant {
                content: String::new(),
                tool_calls: vec![call()],
                reasoning: None,
                name: None,
                reasoning_details: None,
                reasoning_field: None,
            },
        ));
        session.transcript.push((
            MsgId::from("msg_1"),
            Message::Tool {
                tool_call_id: CallId::from("call_1"),
                content: "ran".to_owned(),
            },
        ));
        session.transcript.push((
            MsgId::from("msg_2"),
            Message::Assistant {
                content: String::new(),
                tool_calls: vec![call()],
                reasoning: None,
                name: None,
                reasoning_details: None,
                reasoning_field: None,
            },
        ));

        session.answer_unrun_calls(&[call()], false);

        let results: Vec<_> = session
            .transcript
            .iter()
            .filter_map(|(_, message)| match message {
                Message::Tool { .. } => Some(message.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(results.len(), 2, "one result per occurrence: {results:?}");
        assert_eq!(
            results[0],
            Message::Tool {
                tool_call_id: CallId::from("call_1"),
                content: "ran".to_owned(),
            }
        );
        assert!(
            matches!(&results[1], Message::Tool { content, .. } if content == "interrupted by user"),
            "{:?}",
            results[1]
        );
    }

    #[test]
    fn a_record_the_executor_could_not_verify_still_says_something() {
        let reaped = [Reaped::Unverified {
            pid: 10,
            reason: "the group started 3600s away from the record".to_owned(),
        }];
        assert_eq!(leftover_of(&reaped, false), Some(Leftover::LeftAlone));
    }

    /// Two records can survive at once, and neither says which turn it came from.
    /// Naming a single verdict would attribute another turn's record to this one,
    /// so the weakest one is read: an unverified record still leaves open that its
    /// process is running, and that outranks both a gone record and a stopped one.
    #[test]
    fn an_ambiguous_set_reads_as_its_weakest_verdict() {
        let unverified = |pid| Reaped::Unverified {
            pid,
            reason: "the group started 3600s away from the record".to_owned(),
        };
        assert_eq!(
            leftover_of(&[unverified(10), Reaped::Stopped { pid: 11 }], false),
            Some(Leftover::LeftAlone)
        );
        assert_eq!(
            leftover_of(&[Reaped::Gone, unverified(12)], false),
            Some(Leftover::LeftAlone),
            "a gone record beside an unverified one does not establish that anything ended"
        );
        assert_eq!(
            leftover_of(
                &[unverified(13), Reaped::Gone, Reaped::Stopped { pid: 14 }],
                false,
            ),
            Some(Leftover::LeftAlone)
        );
    }

    /// A record the executor could not settle at all produces no verdict, so a
    /// `Stopped` reached for a different record would otherwise claim the turn's
    /// command was stopped while the unsettled group may still be running.
    #[test]
    fn an_unsettled_record_leaves_the_outcome_open() {
        let reaped = [Reaped::Stopped { pid: 10 }];
        assert_eq!(
            leftover_of(&reaped, true),
            Some(Leftover::LeftAlone),
            "an unsettled record outranks a stop reached for another record"
        );
        assert_eq!(
            leftover_of(&reaped, false),
            Some(Leftover::Stopped),
            "the same verdict is a stop without an unsettled record beside it"
        );
    }

    #[test]
    fn nothing_left_running_says_nothing_worth_saying() {
        assert_eq!(leftover_of(&[], false), None);
        assert_eq!(
            leftover_of(&[Reaped::Gone], false),
            Some(Leftover::Ended),
            "a lone gone record is a claim the command ended"
        );
        assert_eq!(
            leftover_of(&[Reaped::Gone, Reaped::Stopped { pid: 15 }], false),
            Some(Leftover::Ended),
            "a stop is never claimed when another record says the group was gone"
        );
    }

    /// A provider that falls over the way a plugin bug does: inside the turn it
    /// is serving, after that turn is already in the log.
    struct FallsOver;

    #[async_trait]
    impl Provider for FallsOver {
        fn id(&self) -> &str {
            "chat_completions"
        }

        fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
            Ok(WireRequest {
                body: b"{}".to_vec(),
            })
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            panic!("the provider fell over");
        }
    }

    fn session_with(cwd: &Path, keeps: &Keeps, provider: Arc<dyn Provider>) -> Session {
        Session::start(
            settings(cwd),
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            provider,
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        )
    }

    fn committed(keeps: &Keeps) -> Vec<servo_agent_sdk::Event> {
        keeps
            .events()
            .into_iter()
            .filter(|event| event.seq.is_some())
            .collect()
    }

    /// An unwind is caught outside the turn, so the turn it was inside is closed
    /// where the log can see it. Left open, the next resume reads it as a person
    /// interrupting the session, which is not what a plugin panicking means.
    #[tokio::test]
    async fn a_panic_inside_a_turn_is_recorded_as_an_error_not_an_interruption() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut session = session_with(&cwd, &keeps, Arc::new(FallsOver));
        let cancel = CancellationToken::new();
        let unwound = {
            let sending = session.send("hello", &cancel);
            futures::pin_mut!(sending);
            futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
        };
        assert!(unwound.is_err(), "the provider panicked");
        session.abandon_turn().await;

        let events = committed(&keeps);
        let last = events.last().expect("the turn is in the log");
        assert!(
            matches!(
                &last.payload,
                servo_agent_sdk::EventPayload::TurnFinished {
                    reason: servo_agent_sdk::TurnReason::Error,
                    stopped_by: None,
                    ..
                }
            ),
            "{last:?}"
        );
        let repaired = crate::recover::recovery(&events);
        assert!(
            repaired.repair.is_empty(),
            "a turn that was finished needs no repair: {:?}",
            repaired.repair
        );
    }

    /// A provider that announces one call and stops: the reply a sink is handed
    /// just before the transcript would hold it.
    struct CallsOut;

    #[async_trait]
    impl Provider for CallsOut {
        fn id(&self) -> &str {
            "chat_completions"
        }

        fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
            Ok(WireRequest {
                body: b"{}".to_vec(),
            })
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            Ok(Box::pin(futures::stream::iter(vec![
                Ok(ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from("call_a")),
                    name: Some("bash".to_owned()),
                    arguments: Some(r#"{"command":"true"}"#.to_owned()),
                }),
                Ok(ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                    usage: Usage::default(),
                }),
            ])))
        }
    }

    /// A sink that records what it is handed and then falls over on the event
    /// `dies_on` names: a plugin bug that lands after the log has the event and
    /// before the caller does.
    struct DiesOn {
        keeps: Keeps,
        dies_on: fn(&servo_agent_sdk::EventPayload) -> bool,
        /// How many events it falls over on after letting this many through, so a
        /// test can pick which of several it unwinds on.
        passes: std::sync::atomic::AtomicUsize,
    }

    impl crate::EventSink for DiesOn {
        fn write(&self, event: servo_agent_sdk::Event) -> std::io::Result<()> {
            let dies = (self.dies_on)(&event.payload)
                && self
                    .passes
                    .fetch_update(
                        std::sync::atomic::Ordering::SeqCst,
                        std::sync::atomic::Ordering::SeqCst,
                        |passes| passes.checked_sub(1),
                    )
                    .is_err();
            crate::EventSink::write(&self.keeps, event)?;
            assert!(!dies, "the sink fell over");
            Ok(())
        }
    }

    /// A sink that lets `passes` of the events `which` names through and then
    /// falls over on the next one.
    fn dying(
        keeps: &Keeps,
        which: fn(&servo_agent_sdk::EventPayload) -> bool,
        passes: usize,
    ) -> Arc<DiesOn> {
        Arc::new(DiesOn {
            keeps: keeps.clone(),
            dies_on: which,
            passes: std::sync::atomic::AtomicUsize::new(passes),
        })
    }

    fn on_reply(payload: &servo_agent_sdk::EventPayload) -> bool {
        matches!(payload, servo_agent_sdk::EventPayload::ModelResponse { .. })
    }

    fn on_error(payload: &servo_agent_sdk::EventPayload) -> bool {
        matches!(payload, servo_agent_sdk::EventPayload::ModelError { .. })
    }

    fn on_opening(payload: &servo_agent_sdk::EventPayload) -> bool {
        matches!(payload, servo_agent_sdk::EventPayload::TurnStarted { .. })
    }

    fn on_closing(payload: &servo_agent_sdk::EventPayload) -> bool {
        matches!(payload, servo_agent_sdk::EventPayload::TurnFinished { .. })
    }

    fn on_result(payload: &servo_agent_sdk::EventPayload) -> bool {
        matches!(payload, servo_agent_sdk::EventPayload::ToolFinished { .. })
    }

    /// The committed events of one kind, in the order they were recorded.
    fn committed_of(
        keeps: &Keeps,
        which: fn(&servo_agent_sdk::EventPayload) -> bool,
    ) -> Vec<servo_agent_sdk::EventPayload> {
        committed(keeps)
            .into_iter()
            .map(|event| event.payload)
            .filter(which)
            .collect()
    }

    /// The sink can unwind between the `model.response` it recorded and the
    /// transcript entry that would have held the reply. The log announces the
    /// reply's calls either way, so abandoning the turn has to answer them: the
    /// calls are named there, and resume reads that name as a call nothing ran.
    #[tokio::test]
    async fn a_reply_the_sink_refused_after_recording_it_is_still_answered() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(&cwd),
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(CallsOut),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(dying(&keeps, on_reply, 0) as Arc<dyn crate::EventSink>),
        );
        let cancel = CancellationToken::new();
        let unwound = {
            let sending = session.send("hello", &cancel);
            futures::pin_mut!(sending);
            futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
        };
        assert!(unwound.is_err(), "the sink panicked on the reply");
        assert!(
            !session
                .transcript
                .iter()
                .any(|(_, message)| matches!(message, Message::Assistant { .. })),
            "the reply never reached the transcript"
        );

        session.abandon_turn().await;

        let answered: Vec<CallId> = committed(&keeps)
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::ToolFinished { call_id, .. } => Some(call_id),
                _ => None,
            })
            .collect();
        assert_eq!(
            answered,
            vec![CallId::from("call_a")],
            "the call the log announces is answered"
        );
    }

    /// A provider that asks for one command and then answers: the turn runs one
    /// call, which is what a sink has to be able to fall over on.
    #[derive(Default)]
    struct CallsOnce {
        asked: Mutex<usize>,
    }

    #[async_trait]
    impl Provider for CallsOnce {
        fn id(&self) -> &str {
            "chat_completions"
        }

        fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
            Ok(WireRequest {
                body: b"{}".to_vec(),
            })
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            let mut asked = self
                .asked
                .lock()
                .expect("the test does not poison its own lock");
            let first = *asked == 0;
            *asked += 1;
            Ok(Box::pin(futures::stream::iter(if first {
                vec![
                    Ok(ModelDelta::ToolCall {
                        index: 0,
                        id: Some(CallId::from("call_a")),
                        name: Some("bash".to_owned()),
                        arguments: Some(r#"{"command":"true"}"#.to_owned()),
                    }),
                    Ok(ModelDelta::Finish {
                        finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                        usage: Usage::default(),
                    }),
                ]
            } else {
                vec![
                    Ok(ModelDelta::Text {
                        text: "done".to_owned(),
                    }),
                    Ok(ModelDelta::Finish {
                        finish_reason: FinishReason::new(FinishReason::STOP),
                        usage: Usage::default(),
                    }),
                ]
            })))
        }
    }

    /// A provider that announces the same call id in both of its replies: the
    /// id a result from the first reply already answers.
    #[derive(Default)]
    struct ReusesTheId {
        asked: Mutex<usize>,
    }

    #[async_trait]
    impl Provider for ReusesTheId {
        fn id(&self) -> &str {
            "chat_completions"
        }

        fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
            Ok(WireRequest {
                body: b"{}".to_vec(),
            })
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            let mut asked = self
                .asked
                .lock()
                .expect("the test does not poison its own lock");
            let reply = *asked;
            *asked += 1;
            Ok(Box::pin(futures::stream::iter(if reply < 2 {
                vec![
                    Ok(ModelDelta::ToolCall {
                        index: 0,
                        id: Some(CallId::from("call_a")),
                        name: Some("bash".to_owned()),
                        arguments: Some(r#"{"command":"true"}"#.to_owned()),
                    }),
                    Ok(ModelDelta::Finish {
                        finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                        usage: Usage::default(),
                    }),
                ]
            } else {
                vec![
                    Ok(ModelDelta::Text {
                        text: "done".to_owned(),
                    }),
                    Ok(ModelDelta::Finish {
                        finish_reason: FinishReason::new(FinishReason::STOP),
                        usage: Usage::default(),
                    }),
                ]
            })))
        }
    }

    /// A call id a provider uses again is a different call: the result the earlier
    /// reply already has answers the earlier one, so a reply whose record was
    /// handed over but never reached the transcript still needs its own.
    #[tokio::test]
    async fn a_reused_call_id_the_sink_refused_is_answered_again() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(&cwd),
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(ReusesTheId::default()),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            // The first reply is recorded and taken; the second is recorded and
            // the sink falls over, so its call never reaches the transcript.
            Emitter::new(dying(&keeps, on_reply, 1) as Arc<dyn crate::EventSink>),
        );
        let cancel = CancellationToken::new();
        let unwound = {
            let sending = session.send("hello", &cancel);
            futures::pin_mut!(sending);
            futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
        };
        assert!(unwound.is_err(), "the sink panicked on the second reply");

        session.abandon_turn().await;

        let results = committed_of(&keeps, on_result);
        assert_eq!(
            results.len(),
            2,
            "the second reply's call is answered as well as the first's: {results:?}"
        );
    }

    /// A sink that records a turn's opening and then unwinds leaves the session
    /// holding an open turn, so the unwind that follows can close it. Held only in
    /// the log, the turn would read back as an interruption.
    #[tokio::test]
    async fn a_turn_the_sink_refused_to_open_is_still_closed() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(&cwd),
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(Answers::default()),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(dying(&keeps, on_opening, 0) as Arc<dyn crate::EventSink>),
        );
        let cancel = CancellationToken::new();
        let unwound = {
            let sending = session.send("hello", &cancel);
            futures::pin_mut!(sending);
            futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
        };
        assert!(unwound.is_err(), "the sink panicked on the opening");
        assert_eq!(committed_of(&keeps, on_opening).len(), 1);

        session.abandon_turn().await;

        let closes = committed_of(&keeps, on_closing);
        assert_eq!(closes.len(), 1, "the turn is closed exactly once");
        assert!(
            matches!(
                closes[0],
                servo_agent_sdk::EventPayload::TurnFinished {
                    reason: servo_agent_sdk::TurnReason::Error,
                    ..
                }
            ),
            "{:?}",
            closes[0]
        );
    }

    /// A sink that records a turn's ending and then unwinds must not leave the
    /// turn open: closing it again would turn a finished turn into an error.
    #[tokio::test]
    async fn a_turn_the_sink_refused_to_close_is_not_closed_twice() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(&cwd),
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(Answers::default()),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(dying(&keeps, on_closing, 0) as Arc<dyn crate::EventSink>),
        );
        let cancel = CancellationToken::new();
        let unwound = {
            let sending = session.send("hello", &cancel);
            futures::pin_mut!(sending);
            futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
        };
        assert!(unwound.is_err(), "the sink panicked on the ending");

        session.abandon_turn().await;

        let closes = committed_of(&keeps, on_closing);
        assert_eq!(closes.len(), 1, "the turn is closed exactly once");
        assert!(
            !matches!(
                closes[0],
                servo_agent_sdk::EventPayload::TurnFinished {
                    reason: servo_agent_sdk::TurnReason::Error,
                    ..
                }
            ),
            "the turn finished on its own: {:?}",
            closes[0]
        );
    }

    /// A sink that records a command's result and then unwinds must not cost the
    /// call a second result: the abandonment answers what the log announces, and
    /// this call already has one.
    #[tokio::test]
    async fn a_result_the_sink_refused_after_recording_it_is_not_answered_twice() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(&cwd),
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(CallsOnce::default()),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(dying(&keeps, on_result, 0) as Arc<dyn crate::EventSink>),
        );
        let cancel = CancellationToken::new();
        let unwound = {
            let sending = session.send("hello", &cancel);
            futures::pin_mut!(sending);
            futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
        };
        assert!(unwound.is_err(), "the sink panicked on the result");

        session.abandon_turn().await;

        let results = committed_of(&keeps, on_result);
        assert_eq!(results.len(), 1, "one result for the one call: {results:?}");
        let held = session
            .transcript
            .iter()
            .filter(|(_, message)| {
                matches!(
                    message,
                    Message::Tool { tool_call_id, .. } if tool_call_id == &CallId::from("call_a")
                )
            })
            .count();
        assert_eq!(held, 1, "the transcript holds one result for the call");
    }

    /// A turn that unwinds takes its `bash` future with it, and dropping a child
    /// handle does not stop the group: a sink panicking on the output it forwards
    /// leaves the command writing to the workspace while the session reports the
    /// turn abandoned and closes. The record the call wrote is all that still
    /// names the group, so abandoning the turn settles it, here and not at a
    /// resume that comes after the close said everything was over.
    #[tokio::test]
    async fn an_abandoned_turn_stops_the_command_it_was_running() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let records = tempfile::tempdir().expect("a temporary directory");
        let executor: Arc<dyn servo_agent_sdk::Executor> = Arc::new(LocalExecutor::new());
        // What a call leaves behind when its future is dropped mid-await: the
        // group is still running and only its record says so.
        let mut running = executor
            .spawn(servo_agent_sdk::SpawnSpec {
                program: "bash".to_owned(),
                args: vec!["-c".to_owned(), "sleep 30".to_owned()],
                cwd: cwd.clone(),
                env: Vec::new(),
                stdin: servo_agent_sdk::Stdin::Null,
                command_id: None,
                grant: None,
            })
            .expect("the command starts");
        let record = records
            .path()
            .join(format!("{}-0.guard", std::process::id()));
        running.guard(&record).expect("the record is written");

        let mut shell_settings = ShellSettings::new(&cwd);
        shell_settings.guard_dir = Some(records.path().to_path_buf());
        let mut session = Session::start(
            settings(&cwd),
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::clone(&executor), shell_settings),
            Emitter::new(Arc::new(keeps.clone())),
        );

        session.abandon_turn().await;

        let status = tokio::time::timeout(std::time::Duration::from_secs(10), running.wait())
            .await
            .expect("the abandoned turn stopped the command it was running")
            .expect("the command is waited for");
        assert_eq!(status.signal, Some(9), "the group is killed, not left");
        assert!(
            !record.exists(),
            "a settled record is deleted, so a resume has nothing to reconcile"
        );
    }

    /// The calls a reply announced are the panic's leftovers: nothing in the log
    /// vouches for them, and a resume would have to guess. Finishing the turn here
    /// answers them, once, however often the abandonment runs.
    #[tokio::test]
    async fn an_abandoned_turn_answers_the_calls_nobody_reached() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut session = session_with(&cwd, &keeps, Arc::new(UnusedProvider));
        let turn = servo_agent_sdk::TurnId::from("01J0000000000000000000000T");
        session.turn_started(&turn);
        let calls: Vec<ToolCall> = ["call_a", "call_b"]
            .into_iter()
            .map(|call_id| ToolCall {
                call_id: CallId::from(call_id),
                name: "bash".to_owned(),
                arguments_raw: "{}".to_owned(),
            })
            .collect();
        let id = MsgId::from(session.mint("msg"));
        session.transcript.push((
            id,
            Message::Assistant {
                content: String::new(),
                tool_calls: calls,
                reasoning: None,
                name: None,
                reasoning_details: None,
                reasoning_field: None,
            },
        ));

        session.abandon_turn().await;
        session.abandon_turn().await;

        let mut answered: Vec<(CallId, bool)> = committed(&keeps)
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::ToolFinished {
                    call_id,
                    interrupted,
                    ..
                } => Some((call_id, interrupted)),
                _ => None,
            })
            .collect();
        answered.sort_by(|left, right| left.0.cmp(&right.0));
        assert_eq!(
            answered,
            vec![
                (CallId::from("call_a"), true),
                (CallId::from("call_b"), true)
            ]
        );
        let finished = committed(&keeps)
            .into_iter()
            .filter(|event| {
                matches!(
                    event.payload,
                    servo_agent_sdk::EventPayload::TurnFinished { .. }
                )
            })
            .count();
        assert_eq!(finished, 1, "the turn is finished once");
    }

    // --- what a turn asks, records, and leaves behind ---

    /// A provider that plays one scripted attempt per call and keeps every request
    /// it was asked to encode, so a test can tell what the loop sent the model from
    /// what the log says it sent.
    #[derive(Debug, Default)]
    enum Prepared {
        #[default]
        Ready,
        Fail(String),
        Gate(std::sync::Arc<tokio::sync::Notify>),
    }

    #[derive(Debug, Default)]
    struct Plays {
        attempts: Mutex<std::collections::VecDeque<Vec<super::Result<ModelDelta>>>>,
        asked: Mutex<Vec<ModelRequest>>,
        prepared: Mutex<Prepared>,
        prepares: AtomicUsize,
    }

    impl Plays {
        fn new(attempts: impl IntoIterator<Item = Vec<super::Result<ModelDelta>>>) -> Arc<Self> {
            Arc::new(Self {
                attempts: Mutex::new(attempts.into_iter().collect()),
                asked: Mutex::new(Vec::new()),
                prepared: Mutex::new(Prepared::Ready),
                prepares: AtomicUsize::new(0),
            })
        }

        fn failing_to_prepare(
            attempts: impl IntoIterator<Item = Vec<super::Result<ModelDelta>>>,
            error: &str,
        ) -> Arc<Self> {
            let provider = Self::new(attempts);
            *provider.prepared.lock().expect("no test poisons the lock") =
                Prepared::Fail(error.to_owned());
            provider
        }

        fn gated(attempts: impl IntoIterator<Item = Vec<super::Result<ModelDelta>>>) -> Arc<Self> {
            let provider = Self::new(attempts);
            *provider.prepared.lock().expect("no test poisons the lock") =
                Prepared::Gate(std::sync::Arc::new(tokio::sync::Notify::new()));
            provider
        }

        fn prepares(&self) -> usize {
            self.prepares.load(Ordering::SeqCst)
        }

        fn asked(&self) -> Vec<ModelRequest> {
            self.asked.lock().expect("no test poisons the lock").clone()
        }
    }

    #[async_trait]
    impl Provider for Plays {
        fn id(&self) -> &str {
            "test"
        }

        fn encode(&self, req: &ModelRequest) -> super::Result<WireRequest> {
            self.asked
                .lock()
                .expect("no test poisons the lock")
                .push(req.clone());
            Ok(WireRequest {
                body: b"{}".to_vec(),
            })
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn prepare(&self) -> super::Result<()> {
            self.prepares.fetch_add(1, Ordering::SeqCst);
            let gate = match &*self.prepared.lock().expect("no test poisons the lock") {
                Prepared::Ready => return Ok(()),
                Prepared::Fail(error) => return Err(super::Error::Other(error.clone())),
                Prepared::Gate(gate) => gate.clone(),
            };
            gate.notified().await;
            Ok(())
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            let next = self
                .attempts
                .lock()
                .expect("no test poisons the lock")
                .pop_front()
                .unwrap_or_else(|| {
                    vec![Err(super::Error::Other(
                        "the test scripted no more attempts".to_owned(),
                    ))]
                });
            Ok(Box::pin(futures::stream::iter(next)))
        }
    }

    /// A provider that takes its time, so a test can tell the stretch a reply spent
    /// reasoning from the silence before it started. Each entry is how long the
    /// model was quiet before it said that piece.
    struct Paced {
        script: Mutex<std::collections::VecDeque<(std::time::Duration, super::Result<ModelDelta>)>>,
    }

    impl Paced {
        fn new(script: Vec<(std::time::Duration, super::Result<ModelDelta>)>) -> Arc<Self> {
            Arc::new(Self {
                script: Mutex::new(script.into()),
            })
        }
    }

    #[async_trait]
    impl Provider for Paced {
        fn id(&self) -> &str {
            "paced"
        }

        fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
            Ok(WireRequest {
                body: b"{}".to_vec(),
            })
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            let script =
                std::mem::take(&mut *self.script.lock().expect("no test poisons the lock"));
            Ok(Box::pin(futures::stream::unfold(
                script.into_iter(),
                |mut rest| async move {
                    let (quiet, delta) = rest.next()?;
                    tokio::time::sleep(quiet).await;
                    Some((delta, rest))
                },
            )))
        }
    }

    fn finishing(reason: &str) -> super::Result<ModelDelta> {
        Ok(ModelDelta::Finish {
            finish_reason: FinishReason::new(reason),
            usage: Usage::default(),
        })
    }

    /// A provider that holds its second delta until the test has seen the first
    /// one reach the frontend, so a test can tell a live stream from a burst.
    struct Gated {
        release: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
        scripts: Mutex<Vec<Vec<super::Result<ModelDelta>>>>,
    }

    impl Gated {
        fn new(
            release: tokio::sync::oneshot::Receiver<()>,
            scripts: Vec<Vec<super::Result<ModelDelta>>>,
        ) -> Arc<Self> {
            Arc::new(Self {
                release: Mutex::new(Some(release)),
                scripts: Mutex::new(scripts),
            })
        }
    }

    #[async_trait]
    impl Provider for Gated {
        fn id(&self) -> &str {
            "gated"
        }

        fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
            Ok(WireRequest {
                body: b"{}".to_vec(),
            })
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            let release = self
                .release
                .lock()
                .expect("no test poisons the lock")
                .take();
            let script = {
                let mut scripts = self.scripts.lock().expect("no test poisons the lock");
                if scripts.is_empty() {
                    saying("done", FinishReason::STOP)
                } else {
                    scripts.remove(0)
                }
            };
            Ok(Box::pin(futures::stream::unfold(
                (script.into_iter(), release, false),
                |(mut rest, mut release, yielded_first)| async move {
                    if yielded_first && let Some(wait) = release.take() {
                        let _ = wait.await;
                    }
                    let delta = rest.next()?;
                    Some((delta, (rest, release, true)))
                },
            )))
        }
    }

    fn saying(text: &str, reason: &str) -> Vec<super::Result<ModelDelta>> {
        vec![
            Ok(ModelDelta::Text {
                text: text.to_owned(),
            }),
            finishing(reason),
        ]
    }

    /// One `bash` call, as the model would send it.
    fn running(command: &str) -> Vec<super::Result<ModelDelta>> {
        let arguments = serde_json::json!({
            "command": command,
            "description": "a command the turn ran",
        })
        .to_string();
        vec![
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_1")),
                name: Some("bash".to_owned()),
                arguments: Some(arguments),
            }),
            finishing(FinishReason::TOOL_CALLS),
        ]
    }

    /// A hook that answers one point with the closure a test gives it, so a verdict
    /// can be described where it is used instead of in a struct per behaviour.
    struct Hooked<F> {
        point: servo_agent_sdk::HookPoint,
        act: F,
    }

    #[async_trait]
    impl<F> servo_agent_sdk::Hook for Hooked<F>
    where
        F: Fn(
                &mut servo_agent_sdk::HookEvent<'_>,
            ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome>
            + Send
            + Sync
            + 'static,
    {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            self.point
        }

        async fn call(
            &self,
            event: &mut servo_agent_sdk::HookEvent<'_>,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            (self.act)(event)
        }
    }

    fn pointed<F>(
        plugin: &str,
        point: servo_agent_sdk::HookPoint,
        act: F,
    ) -> servo_agent_sdk::RegisteredHook
    where
        F: Fn(
                &mut servo_agent_sdk::HookEvent<'_>,
            ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome>
            + Send
            + Sync
            + 'static,
    {
        servo_agent_sdk::RegisteredHook::new(plugin, Arc::new(Hooked { point, act }))
    }

    /// A configured user handler test double: it answers from the owned payload
    /// and records each one it was handed.
    struct Configured {
        point: servo_agent_sdk::HookPoint,
        handler: String,
        seen: Arc<Mutex<Vec<servo_agent_sdk::HookPayload>>>,
        answer: Box<
            dyn Fn(&servo_agent_sdk::HookPayload) -> servo_agent_sdk::HookOutcome + Send + Sync,
        >,
    }

    #[async_trait]
    impl servo_agent_sdk::Hook for Configured {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            self.point
        }

        fn priority(&self) -> i32 {
            i32::MAX
        }

        fn configured_handler(&self) -> bool {
            true
        }

        fn handler_id(&self) -> Option<String> {
            Some(self.handler.clone())
        }

        async fn call_payload(
            &self,
            payload: &servo_agent_sdk::HookPayload,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            self.seen.lock().expect("seen").push(payload.clone());
            Ok((self.answer)(payload))
        }

        async fn call(
            &self,
            _event: &mut servo_agent_sdk::HookEvent<'_>,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    fn configured_into<F>(
        hooks: &mut Vec<servo_agent_sdk::RegisteredHook>,
        seen: &Arc<Mutex<Vec<servo_agent_sdk::HookPayload>>>,
        handler: &str,
        point: servo_agent_sdk::HookPoint,
        answer: F,
    ) where
        F: Fn(&servo_agent_sdk::HookPayload) -> servo_agent_sdk::HookOutcome
            + Send
            + Sync
            + 'static,
    {
        hooks.push(servo_agent_sdk::RegisteredHook::new(
            "hooks",
            Arc::new(Configured {
                point,
                handler: handler.to_owned(),
                seen: Arc::clone(seen),
                answer: Box::new(answer),
            }),
        ));
    }

    fn configured<F>(
        handler: &str,
        point: servo_agent_sdk::HookPoint,
        answer: F,
    ) -> (
        servo_agent_sdk::RegisteredHook,
        Arc<Mutex<Vec<servo_agent_sdk::HookPayload>>>,
    )
    where
        F: Fn(&servo_agent_sdk::HookPayload) -> servo_agent_sdk::HookOutcome
            + Send
            + Sync
            + 'static,
    {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut hooks = Vec::new();
        configured_into(&mut hooks, &seen, handler, point, answer);
        (hooks.pop().expect("one hook"), seen)
    }

    fn take_seen(
        seen: &Arc<Mutex<Vec<servo_agent_sdk::HookPayload>>>,
    ) -> Vec<servo_agent_sdk::HookPayload> {
        std::mem::take(&mut *seen.lock().expect("seen"))
    }

    fn points(seen: &[servo_agent_sdk::HookPayload]) -> Vec<servo_agent_sdk::HookPoint> {
        seen.iter().map(|payload| payload.point).collect()
    }

    struct Instructions;

    impl servo_agent_sdk::PromptContribution for Instructions {
        fn id(&self) -> &'static str {
            "instructions"
        }

        fn order(&self) -> i32 {
            10
        }

        fn render(&self, _: &PromptEnv) -> Option<String> {
            Some("# Rules\n".to_owned())
        }

        fn render_reporting(
            &self,
            env: &PromptEnv,
            report: &mut dyn FnMut(servo_agent_sdk::InstructionSource),
        ) -> Option<String> {
            report(servo_agent_sdk::InstructionSource {
                path: "AGENTS.md".to_owned(),
                contribution: "instructions".to_owned(),
                kind: "context_file".to_owned(),
                bytes: 5_000,
                truncated: true,
            });
            self.render(env)
        }
    }

    fn instructed_prompt() -> crate::prompt::Prompt {
        let mut registry = servo_agent_sdk::Registry::new("instructions");
        registry.prompt(Arc::new(Instructions));
        let mut contributions = servo_agent_sdk::Contributions::default();
        contributions.add(registry);
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
            &contributions,
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
    }

    fn configured_session(
        cwd: &Path,
        keeps: &Keeps,
        provider: Arc<dyn Provider>,
        hooks: Vec<servo_agent_sdk::RegisteredHook>,
        prompt: crate::prompt::Prompt,
        approval: servo_agent_sdk::ApprovalReport,
    ) -> Session {
        let mut set = settings(cwd);
        set.hooks = hooks;
        let mut session = Session::start(
            set,
            prompt,
            provider,
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );
        session.set_approvals(approval);
        session
    }

    fn asks(
        asks: bool,
        headless: servo_agent_sdk::ApprovalPolicy,
    ) -> servo_agent_sdk::ApprovalReport {
        servo_agent_sdk::ApprovalReport { asks, headless }
    }

    /// A hook that writes down who was asked what, and how many times the
    /// session has asked that plugin, which it can only count if its state is kept.
    struct Lifecycle {
        point: servo_agent_sdk::HookPoint,
        raises: bool,
        heard: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl servo_agent_sdk::Hook for Lifecycle {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            self.point
        }

        async fn call(
            &self,
            _: &mut servo_agent_sdk::HookEvent<'_>,
            ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            let asked = ctx.with_state(|asked: &mut u32| {
                *asked += 1;
                *asked
            });
            self.heard
                .lock()
                .unwrap()
                .push(format!("{} {} {asked}", ctx.plugin(), self.point));
            if self.raises {
                return Err(servo_agent_sdk::Error::Other("on purpose".to_owned()));
            }
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    /// Both ends of the session for each of `plugins`; one named `bad` raises.
    fn lifecycle(
        plugins: &[&str],
        heard: &Arc<Mutex<Vec<String>>>,
    ) -> Vec<servo_agent_sdk::RegisteredHook> {
        use servo_agent_sdk::HookPoint::{SessionEnd, SessionStart};
        plugins
            .iter()
            .flat_map(|plugin| {
                [SessionStart, SessionEnd].map(|point| {
                    servo_agent_sdk::RegisteredHook::new(
                        *plugin,
                        Arc::new(Lifecycle {
                            point,
                            raises: *plugin == "bad",
                            heard: Arc::clone(heard),
                        }),
                    )
                })
            })
            .collect()
    }

    /// A session hooked by `plugins`, whose reloads enable each of `reloads` in
    /// turn, with what its hooks heard.
    fn hooked_session(
        cwd: &Path,
        plugins: &[&str],
        reloads: &[&[&str]],
    ) -> (Session, Arc<Mutex<Vec<String>>>) {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let mut set = settings(cwd);
        set.hooks = lifecycle(plugins, &heard);
        let mut session =
            session_with_settings(cwd, &Keeps::default(), set, Arc::new(UnusedProvider));
        let next = Mutex::new(
            reloads
                .iter()
                .map(|plugins| lifecycle(plugins, &heard))
                .collect::<std::collections::VecDeque<_>>(),
        );
        let cwd = cwd.to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&cwd, reload_prompt("after"));
            fresh.hooks = next.lock().unwrap().pop_front().expect("another reload");
            Ok(fresh)
        })));
        (session, heard)
    }

    fn said(heard: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        std::mem::take(&mut *heard.lock().unwrap())
    }

    #[tokio::test]
    async fn a_reload_keeps_hook_state_and_pairs_each_plugins_start_with_an_end() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let (mut session, heard) =
            hooked_session(cwd.path(), &["kept", "gone"], &[&["kept", "new"]]);
        session.announce_start().await;
        assert_eq!(
            said(&heard),
            ["gone session_start 1", "kept session_start 1"]
        );

        session.reload().await.expect("the reload succeeds");
        assert_eq!(said(&heard), ["gone session_end 2", "new session_start 1"]);

        session.end(EndReason::Completed).await.expect("ends");
        assert_eq!(said(&heard), ["kept session_end 2", "new session_end 2"]);
    }

    #[tokio::test]
    async fn a_reload_before_the_session_starts_announces_nothing() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let (mut session, heard) = hooked_session(cwd.path(), &["gone"], &[&["new"]]);

        session.reload().await.expect("the reload succeeds");
        assert!(said(&heard).is_empty());

        session.announce_start().await;
        assert_eq!(said(&heard), ["new session_start 1"]);
    }

    #[tokio::test]
    async fn a_faulted_plugin_stays_off_across_reloads() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let (mut session, heard) = hooked_session(cwd.path(), &["bad"], &[&["bad"], &[], &["bad"]]);
        session.announce_start().await;
        assert_eq!(said(&heard), ["bad session_start 1"]);

        for _ in 0..3 {
            session.reload().await.expect("the reload succeeds");
        }
        session.end(EndReason::Completed).await.expect("ends");
        assert!(said(&heard).is_empty());
    }

    fn session_watched(
        cwd: &Path,
        keeps: &Keeps,
        provider: Arc<dyn Provider>,
        hooks: Vec<servo_agent_sdk::RegisteredHook>,
    ) -> Session {
        Session::start(
            SessionSettings {
                hooks,
                ..settings(cwd)
            },
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            provider,
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        )
    }

    fn on_input(payload: &servo_agent_sdk::EventPayload) -> bool {
        matches!(payload, servo_agent_sdk::EventPayload::UserMessage { .. })
    }

    fn on_request(payload: &servo_agent_sdk::EventPayload) -> bool {
        matches!(payload, servo_agent_sdk::EventPayload::ModelRequest { .. })
    }

    fn on_retry(payload: &servo_agent_sdk::EventPayload) -> bool {
        matches!(payload, servo_agent_sdk::EventPayload::ModelRetry { .. })
    }

    fn on_veto(payload: &servo_agent_sdk::EventPayload) -> bool {
        matches!(payload, servo_agent_sdk::EventPayload::ToolVetoed { .. })
    }

    fn on_warning(payload: &servo_agent_sdk::EventPayload) -> bool {
        matches!(payload, servo_agent_sdk::EventPayload::Warning { .. })
    }

    fn on_resumed(payload: &servo_agent_sdk::EventPayload) -> bool {
        matches!(
            payload,
            servo_agent_sdk::EventPayload::SessionResumed { .. }
        )
    }

    /// The tool results the model read in the request at `which`, in order.
    fn results_in(request: &ModelRequest) -> Vec<String> {
        request
            .messages
            .iter()
            .filter_map(|message| match message {
                Message::Tool { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect()
    }

    /// What a command wrote reaches both the log and the next request: the result is
    /// the only thing that tells the model what its call did, and the log is the only
    /// thing a resume can answer from.
    #[tokio::test]
    async fn a_command_a_turn_ran_is_recorded_with_what_it_wrote() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            running("printf 'from the command'"),
            saying("done", FinishReason::STOP),
        ]);
        let mut session = session_with(&cwd, &keeps, provider.clone());
        let turn = session
            .send("run it", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        assert_eq!(
            turn.stopped_by, None,
            "no plugin ended a turn that finished"
        );
        let results = committed_of(&keeps, on_result);
        let [
            servo_agent_sdk::EventPayload::ToolFinished {
                call_id,
                exit_code,
                output_inline,
                ..
            },
        ] = &results[..]
        else {
            panic!("one result: {results:?}");
        };
        assert_eq!(call_id, &CallId::from("call_1"));
        assert_eq!(*exit_code, Some(0), "the command ran and exited cleanly");
        assert!(
            output_inline.contains("from the command"),
            "the log keeps what the command wrote: {output_inline}"
        );
        assert_eq!(
            committed_of(&keeps, |payload: &servo_agent_sdk::EventPayload| matches!(
                payload,
                servo_agent_sdk::EventPayload::ToolStarted { .. }
            ))
            .len(),
            1,
            "the call is announced once, before it runs"
        );
        let asked = provider.asked();
        assert_eq!(asked.len(), 2, "the model is asked again once the call ran");
        let second = asked.last().expect("two requests");
        let results = results_in(second);
        assert_eq!(results.len(), 1, "the call has one result");
        assert!(
            results[0].contains("from the command"),
            "the result is what the next request cites: {results:?}"
        );
    }

    /// A thought is part of the reply: it is recorded with it, and it is sent back
    /// with the turn it belonged to. A thinking-mode endpoint rejects a tool
    /// continuation that drops it, so the echo is what keeps the next round legal.
    #[tokio::test]
    async fn what_the_model_thought_is_recorded_and_sent_back_with_its_turn() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut first = vec![Ok(ModelDelta::Reasoning {
            text: "look first".to_owned(),
            details: None,
            field: None,
        })];
        first.extend(running("printf 'ran'"));
        let provider = Plays::new([first, saying("done", FinishReason::STOP)]);
        let mut session = session_with(&cwd, &keeps, provider.clone());
        session
            .send("do it", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let replies = committed_of(&keeps, |payload| {
            matches!(payload, servo_agent_sdk::EventPayload::ModelResponse { .. })
        });
        let servo_agent_sdk::EventPayload::ModelResponse {
            reasoning,
            thought_ms,
            ..
        } = &replies[0]
        else {
            panic!("a reply: {replies:?}");
        };
        assert_eq!(reasoning.as_deref(), Some("look first"));
        assert!(
            thought_ms.is_some(),
            "the wait before the thought is timed: {thought_ms:?}"
        );
        let thought = session
            .transcript
            .iter()
            .find_map(|(_, message)| message.reasoning().map(str::to_owned));
        assert_eq!(
            thought.as_deref(),
            Some("look first"),
            "the transcript keeps the thought the log has"
        );

        let asked = provider.asked();
        let echoed = asked[1].messages.iter().find_map(|message| match message {
            Message::Assistant { reasoning, .. } => reasoning.clone(),
            _ => None,
        });
        assert_eq!(
            echoed.as_deref(),
            Some("look first"),
            "the turn that thought goes back with what it thought"
        );
    }

    /// The structured thought and who served the reply ride on the reply: the
    /// fragments arrive in order and are kept verbatim, the transcript's message
    /// carries the entries so the next request can echo them, and the served
    /// model is a fact of the log only.
    #[tokio::test]
    async fn a_reply_records_its_structured_thought_and_who_served_it() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let first = serde_json::json!({"type": "reasoning.text", "text": "a", "index": 0});
        let second = serde_json::json!({"type": "reasoning.text", "text": "b", "index": 1});
        let provider = Plays::new([vec![
            Ok(ModelDelta::Reasoning {
                text: "a".to_owned(),
                details: Some(vec![first.clone()]),
                field: None,
            }),
            Ok(ModelDelta::Reasoning {
                text: "b".to_owned(),
                details: Some(vec![second.clone()]),
                field: None,
            }),
            Ok(ModelDelta::Text {
                text: "done".to_owned(),
            }),
            Ok(ModelDelta::Served(servo_agent_sdk::ServedBy {
                model: Some("gpt-5-2025-08-07".to_owned()),
                system_fingerprint: Some("fp_1".to_owned()),
                service_tier: None,
            })),
            finishing(FinishReason::STOP),
        ]]);
        let mut session = session_with(&cwd, &keeps, provider);
        session
            .send("go", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let replies = committed_of(&keeps, on_reply);
        let servo_agent_sdk::EventPayload::ModelResponse {
            reasoning,
            reasoning_details,
            served,
            ..
        } = &replies[0]
        else {
            panic!("a reply: {replies:?}");
        };
        assert_eq!(reasoning.as_deref(), Some("ab"));
        assert_eq!(
            reasoning_details.as_deref(),
            Some(&[first.clone(), second.clone()][..])
        );
        let served = served.as_ref().expect("the endpoint said who served it");
        assert_eq!(served.model.as_deref(), Some("gpt-5-2025-08-07"));
        assert_eq!(served.system_fingerprint.as_deref(), Some("fp_1"));
        let kept = session
            .transcript
            .iter()
            .find_map(|(_, message)| message.reasoning_details().map(<[_]>::to_vec));
        assert_eq!(kept, Some(vec![first, second]));
    }

    /// An endpoint that sends neither leaves the record exactly as it was.
    #[tokio::test]
    async fn a_reply_that_names_neither_records_neither() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([vec![
            Ok(ModelDelta::Reasoning {
                text: "plain".to_owned(),
                details: None,
                field: None,
            }),
            Ok(ModelDelta::Text {
                text: "done".to_owned(),
            }),
            finishing(FinishReason::STOP),
        ]]);
        let mut session = session_with(&cwd, &keeps, provider);
        session
            .send("go", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let replies = committed_of(&keeps, on_reply);
        let json = serde_json::to_value(&replies[0]).unwrap();
        assert!(json.get("served").is_none(), "{json}");
        assert!(json.get("reasoning_details").is_none(), "{json}");
        assert!(
            session
                .transcript
                .iter()
                .all(|(_, message)| message.reasoning_details().is_none())
        );
    }

    #[tokio::test]
    async fn structured_thought_is_redacted_before_the_log_and_the_transcript_keep_it() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([vec![
            Ok(ModelDelta::Reasoning {
                text: "plain".to_owned(),
                details: Some(vec![serde_json::json!({
                    "type": "reasoning.text",
                    "index": 0,
                    "text": "session-secret thought",
                })]),
                field: None,
            }),
            Ok(ModelDelta::Text {
                text: "done".to_owned(),
            }),
            finishing(FinishReason::STOP),
        ]]);
        let mut session = session_with(&cwd, &keeps, provider);
        session.set_redaction(test_redaction());
        session
            .send("go", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
        assert!(!all_events.contains("session-secret"), "{all_events}");
        assert!(all_events.contains("[redacted] thought"), "{all_events}");
        let kept = session
            .transcript
            .iter()
            .find_map(|(_, message)| message.reasoning_details().map(<[_]>::to_vec))
            .expect("the entries are kept");
        assert_eq!(kept[0]["index"], 0);
        assert_eq!(kept[0]["text"], "[redacted] thought");
    }

    /// An exhausted quota ends the turn at once and is logged as what it is,
    /// instead of spending the retries and reporting a rate limit.
    #[tokio::test]
    async fn an_exhausted_quota_is_not_retried_and_is_logged_as_quota() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([vec![Err(super::Error::Status {
            status: 429,
            message: "You exceeded your current quota".to_owned(),
            retry_after_ms: None,
            api_error: Some(Box::new({
                let mut api_error = servo_agent_sdk::ApiError::default();
                api_error.code = Some("insufficient_quota".to_owned());
                api_error
            })),
        })]]);
        let mut session = session_with(&cwd, &keeps, provider.clone());
        let error = session
            .send("hello", &CancellationToken::new())
            .await
            .expect_err("the account has no quota left");
        assert!(!error.is_retryable(), "{error:?}");

        assert_eq!(provider.asked().len(), 1, "no second attempt was made");
        let retries = committed_of(&keeps, |payload| {
            matches!(payload, servo_agent_sdk::EventPayload::ModelRetry { .. })
        });
        assert!(retries.is_empty(), "{retries:?}");
        let errors = committed_of(&keeps, on_error);
        let [servo_agent_sdk::EventPayload::ModelError { error_kind, .. }] = &errors[..] else {
            panic!("one model error: {errors:?}");
        };
        assert_eq!(error_kind.as_str(), servo_agent_sdk::ErrorKind::QUOTA);
    }

    /// A status failure whose error envelope carries `code`.
    fn refusal(status: u16, message: &str, code: Option<&str>) -> super::Result<ModelDelta> {
        Err(super::Error::Status {
            status,
            message: message.to_owned(),
            retry_after_ms: None,
            api_error: code.map(|code| {
                let mut api_error = servo_agent_sdk::ApiError::default();
                api_error.code = Some(code.to_owned());
                Box::new(api_error)
            }),
        })
    }

    /// Writes down what a `model.response` hook can read of the over-limit flag.
    struct LengthProbe(Arc<Mutex<Vec<bool>>>);

    #[async_trait]
    impl servo_agent_sdk::Hook for LengthProbe {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::ModelResponse
        }

        async fn call(
            &self,
            _event: &mut servo_agent_sdk::HookEvent<'_>,
            ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            self.0.lock().unwrap().push(ctx.rejected_for_length());
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    /// An over-limit rejection is a structured signal: the failure that ends the
    /// turn marks the context it publishes, the reply that recovers from it is
    /// still told so by the `model.response` hooks, and the flag is gone after.
    #[tokio::test]
    async fn an_over_limit_rejection_marks_the_published_context_until_the_next_reply() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let provider = Plays::new([
            vec![refusal(
                400,
                "too many tokens",
                Some("context_length_exceeded"),
            )],
            saying("fits now", FinishReason::STOP),
        ]);
        let mut set = settings(&cwd);
        set.hooks = vec![servo_agent_sdk::RegisteredHook::new(
            "probe",
            Arc::new(LengthProbe(Arc::clone(&seen))),
        )];
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
        let shared = crate::child::SharedContext::default();
        session.share_context(&shared);
        assert!(!shared.get().rejected_for_length);

        let error = session
            .send("a very long ask", &CancellationToken::new())
            .await
            .expect_err("the endpoint refused the length");
        assert!(error.is_context_length(), "{error:?}");
        assert!(shared.get().rejected_for_length, "the failure is published");
        let errors = committed_of(&keeps, on_error);
        let [servo_agent_sdk::EventPayload::ModelError { error_kind, .. }] = &errors[..] else {
            panic!("one model error: {errors:?}");
        };
        assert_eq!(
            error_kind.as_str(),
            servo_agent_sdk::ErrorKind::CONTEXT_LENGTH
        );
        assert_eq!(
            provider.asked().len(),
            1,
            "a permanent refusal is not retried"
        );

        session
            .send("something shorter", &CancellationToken::new())
            .await
            .expect("the next reply lands");
        assert_eq!(
            *seen.lock().unwrap(),
            [true],
            "the reply's own hooks still see the failure it recovers from"
        );
        assert!(!shared.get().rejected_for_length, "the reply cleared it");
    }

    /// Only the structured code says the request was too long. A status or a
    /// phrase that sounds like it does not, and neither does another refusal.
    #[tokio::test]
    async fn only_the_structured_code_marks_the_context_as_rejected_for_length() {
        for (status, message, code) in [
            (400, "maximum context length is 8192 tokens", None),
            (400, "bad request", Some("invalid_value")),
            (
                429,
                "You exceeded your current quota",
                Some("insufficient_quota"),
            ),
            (422, "context_length_exceeded", None),
        ] {
            let cwd = std::env::temp_dir();
            let keeps = Keeps::default();
            let provider = Plays::new([vec![refusal(status, message, code)]]);
            let mut session = session_with(&cwd, &keeps, provider);
            let shared = crate::child::SharedContext::default();
            session.share_context(&shared);

            session
                .send("ask", &CancellationToken::new())
                .await
                .expect_err("the endpoint refused");

            assert!(
                !shared.get().rejected_for_length,
                "{status} {message} {code:?}"
            );
        }
    }

    /// The flag says what the endpoint's last answer was. A later refusal for
    /// another reason replaces it rather than leaving a stale cause on screen.
    #[tokio::test]
    async fn a_later_failure_for_another_reason_clears_the_flag() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            vec![refusal(400, "too long", Some("context_length_exceeded"))],
            vec![refusal(401, "bad key", None)],
        ]);
        let mut session = session_with(&cwd, &keeps, provider);
        let shared = crate::child::SharedContext::default();
        session.share_context(&shared);

        session
            .send("one", &CancellationToken::new())
            .await
            .expect_err("too long");
        assert!(shared.get().rejected_for_length);
        session
            .send("two", &CancellationToken::new())
            .await
            .expect_err("a bad key");
        assert!(!shared.get().rejected_for_length);
    }

    /// A refresh of what the session publishes, such as a model switch, is not a
    /// reply: it leaves the flag as the last answer set it.
    #[tokio::test]
    async fn republishing_the_context_keeps_the_flag_until_a_reply_clears_it() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([vec![refusal(
            400,
            "too long",
            Some("context_length_exceeded"),
        )]]);
        let mut set = settings(&cwd);
        set.reasoning.context_window = Some(100);
        let mut session = session_with_settings(&cwd, &keeps, set, provider);
        let shared = crate::child::SharedContext::default();
        session.share_context(&shared);
        session
            .send("one", &CancellationToken::new())
            .await
            .expect_err("too long");

        session.sync_context();

        assert!(shared.get().rejected_for_length);
    }

    #[test]
    fn a_reply_keeps_the_last_served_and_every_fragment_of_details_in_order() {
        let mut reply = super::Reply::default();
        reply.apply(ModelDelta::Reasoning {
            text: "a".to_owned(),
            details: Some(vec![serde_json::json!({"n": 1})]),
            field: None,
        });
        reply.apply(ModelDelta::Reasoning {
            text: "b".to_owned(),
            details: None,
            field: None,
        });
        reply.apply(ModelDelta::Reasoning {
            text: "c".to_owned(),
            details: Some(vec![
                serde_json::json!({"n": 2}),
                serde_json::json!({"n": 3}),
            ]),
            field: None,
        });
        assert_eq!(reply.reasoning, "abc");
        assert_eq!(
            reply.reasoning_details,
            Some(vec![
                serde_json::json!({"n": 1}),
                serde_json::json!({"n": 2}),
                serde_json::json!({"n": 3}),
            ])
        );

        assert_eq!(reply.served, None);
        reply.apply(ModelDelta::Served(servo_agent_sdk::ServedBy {
            model: Some("first".to_owned()),
            ..Default::default()
        }));
        reply.apply(ModelDelta::Served(servo_agent_sdk::ServedBy {
            model: Some("second".to_owned()),
            ..Default::default()
        }));
        assert_eq!(
            reply.served.and_then(|served| served.model).as_deref(),
            Some("second")
        );
    }

    /// Streamed fragments of one thought are one entry in the record, exactly the
    /// entry a whole reply would have carried, so what is echoed back is the same
    /// either way.
    #[test]
    fn a_reply_merges_streamed_details_of_one_thought_into_the_whole_entry() {
        let text = |text: &str, signature: serde_json::Value| serde_json::json!({"type": "reasoning.text", "text": text, "signature": signature, "index": 0});
        let mut reply = super::Reply::default();
        for (fragment, signature) in [("one ", serde_json::Value::Null), ("two", "sig".into())] {
            reply.apply(ModelDelta::Reasoning {
                text: String::new(),
                details: Some(vec![text(fragment, signature)]),
                field: None,
            });
        }
        assert_eq!(reply.reasoning, "");
        assert_eq!(
            reply.reasoning_details,
            Some(vec![text("one two", "sig".into())])
        );
    }

    /// A delta that carries only structured entries has no thought to show, so it
    /// draws nothing: an empty thought is a blank row on a surface.
    #[test]
    fn a_delta_with_details_and_no_text_draws_no_thought() {
        let req_id = servo_agent_sdk::ReqId::from("req_1");
        let only_details = ModelDelta::Reasoning {
            text: String::new(),
            details: Some(vec![
                serde_json::json!({"type": "reasoning.encrypted", "data": "d"}),
            ]),
            field: None,
        };
        assert_eq!(super::delta_event(&req_id, &only_details), None);
        let spoken = ModelDelta::Reasoning {
            text: "hm".to_owned(),
            details: None,
            field: None,
        };
        assert!(matches!(
            super::delta_event(&req_id, &spoken),
            Some(servo_agent_sdk::EventPayload::ModelDelta { reasoning: Some(text), .. }) if text == "hm"
        ));
    }

    /// A thought is timed across its own window: from the first thing the model
    /// thought to the first thing it said afterwards. The silence before the first
    /// token is the model reading the request, and counting it named the wrong
    /// stretch of the turn — the surface counts the thought it is watching, so the
    /// log has to count the same window.
    #[tokio::test]
    async fn a_thought_is_timed_across_the_window_it_spans() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Paced::new(vec![
            // Longer than any window below, so a clock that started at the request
            // cannot land inside the range the assertion allows.
            (
                std::time::Duration::from_millis(220),
                Ok(ModelDelta::Reasoning {
                    text: "look first".to_owned(),
                    details: None,
                    field: None,
                }),
            ),
            (
                std::time::Duration::from_millis(60),
                Ok(ModelDelta::Reasoning {
                    text: " then look again".to_owned(),
                    details: None,
                    field: None,
                }),
            ),
            (
                std::time::Duration::from_millis(0),
                Ok(ModelDelta::Text {
                    text: "done".to_owned(),
                }),
            ),
            (
                std::time::Duration::from_millis(0),
                finishing(FinishReason::STOP),
            ),
        ]);
        let mut session = session_with(&cwd, &keeps, provider);
        session
            .send("do it", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let replies = committed_of(&keeps, |payload| {
            matches!(payload, servo_agent_sdk::EventPayload::ModelResponse { .. })
        });
        let servo_agent_sdk::EventPayload::ModelResponse {
            reasoning,
            thought_ms,
            ..
        } = &replies[0]
        else {
            panic!("a reply: {replies:?}");
        };
        assert_eq!(
            reasoning.as_deref(),
            Some("look first then look again"),
            "the reply keeps both pieces of the thought"
        );
        let thought = thought_ms.expect("the thought is timed");
        assert!(
            (40..170).contains(&thought),
            "the thought's window, not the 220ms the model was quiet before it: {thought}ms"
        );
    }

    /// A call whose arguments are not the shape `bash` takes can never run, and
    /// still owes the model exactly one result: the parse failure, verbatim.
    #[tokio::test]
    async fn arguments_a_call_cannot_parse_become_the_calls_only_result() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            vec![
                Ok(ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from("call_1")),
                    name: Some("bash".to_owned()),
                    arguments: Some("this is not json".to_owned()),
                }),
                finishing(FinishReason::TOOL_CALLS),
            ],
            saying("sorry", FinishReason::STOP),
        ]);
        let mut session = session_with(&cwd, &keeps, provider.clone());
        session
            .send("run it", &CancellationToken::new())
            .await
            .expect("a call that never ran is not a failed turn");

        let results = committed_of(&keeps, on_result);
        let [servo_agent_sdk::EventPayload::ToolFinished { output_inline, .. }] = &results[..]
        else {
            panic!("one result: {results:?}");
        };
        assert!(
            output_inline.starts_with("invalid arguments:"),
            "the model is told the arguments were the problem: {output_inline}"
        );
        assert!(
            committed(&keeps).iter().all(|event| !matches!(
                event.payload,
                servo_agent_sdk::EventPayload::ToolStarted { .. }
            )),
            "a call that never parsed never ran"
        );
        assert_eq!(
            provider.asked().len(),
            2,
            "the model is told what went wrong and asked again"
        );
    }

    /// A call that leaves `description` blank is a call with no label, and the
    /// label is the part of the call a person reads. The key is required, so an
    /// omitted one never parses; a blank one parses, and is refused here rather
    /// than run under a head nobody wrote.
    #[tokio::test]
    async fn a_call_that_does_not_say_what_it_does_does_not_run() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            vec![
                Ok(ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from("call_1")),
                    name: Some("bash".to_owned()),
                    arguments: Some(r#"{"command":"ls","description":"   "}"#.to_owned()),
                }),
                finishing(FinishReason::TOOL_CALLS),
            ],
            saying("sorry", FinishReason::STOP),
        ]);
        let mut session = session_with(&cwd, &keeps, provider.clone());
        session
            .send("run it", &CancellationToken::new())
            .await
            .expect("a call that never ran is not a failed turn");

        let results = committed_of(&keeps, on_result);
        let [servo_agent_sdk::EventPayload::ToolFinished { output_inline, .. }] = &results[..]
        else {
            panic!("one result: {results:?}");
        };
        assert!(
            output_inline.contains("`description` is required"),
            "the model is told which argument is missing: {output_inline}"
        );
        assert!(
            committed(&keeps).iter().all(|event| !matches!(
                event.payload,
                servo_agent_sdk::EventPayload::ToolStarted { .. }
            )),
            "a call with no description never ran"
        );
        assert_eq!(
            provider.asked().len(),
            2,
            "the model is told what went wrong and asked again"
        );
    }

    /// What a `tool.after` hook writes is what the model reads and what the log
    /// keeps: a hook that trims output would otherwise only reach one of them.
    #[tokio::test]
    async fn a_tool_after_hook_rewrites_what_the_model_and_the_log_read() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            running("printf 'the whole output'"),
            saying("done", FinishReason::STOP),
        ]);
        let hooks = vec![pointed(
            "trimmer",
            servo_agent_sdk::HookPoint::ToolAfter,
            |event: &mut servo_agent_sdk::HookEvent<'_>| {
                let servo_agent_sdk::HookEvent::ToolAfter { output } = event else {
                    panic!("asked at another point");
                };
                output.set_text("the rewritten output");
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        )];
        let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
        session
            .send("run it", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let results = committed_of(&keeps, on_result);
        let [servo_agent_sdk::EventPayload::ToolFinished { output_inline, .. }] = &results[..]
        else {
            panic!("one result: {results:?}");
        };
        assert_eq!(
            output_inline, "the rewritten output",
            "the log keeps what the hook wrote"
        );
        let asked = provider.asked();
        let second = asked.last().expect("two requests");
        let cited = results_in(second);
        assert_eq!(cited.len(), 1, "the call has one result");
        assert_eq!(
            cited[0], "exit=0 0.0s\nthe rewritten output",
            "and the model reads the same text"
        );
    }

    /// A refused call never ran, so it gets no start: the log says who refused it
    /// and the model is told why, and the turn goes on.
    #[tokio::test]
    async fn a_tool_before_hook_that_denies_a_call_leaves_it_unrun() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            running("printf 'never runs'"),
            saying("understood", FinishReason::STOP),
        ]);
        let hooks = vec![pointed(
            "gate",
            servo_agent_sdk::HookPoint::ToolBefore,
            |event: &mut servo_agent_sdk::HookEvent<'_>| {
                let servo_agent_sdk::HookEvent::ToolBefore { call } = event else {
                    panic!("asked at another point");
                };
                assert_eq!(
                    call.args.command, "printf 'never runs'",
                    "the hook is shown what the call would run"
                );
                Ok(servo_agent_sdk::HookOutcome::Deny {
                    reason: "writes are off today".to_owned(),
                })
            },
        )];
        let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
        session
            .send("run it", &CancellationToken::new())
            .await
            .expect("a refused call is not a failed turn");

        let vetoed = committed_of(&keeps, on_veto);
        let [
            servo_agent_sdk::EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
            },
        ] = &vetoed[..]
        else {
            panic!("one refusal: {vetoed:?}");
        };
        assert_eq!(call_id, &CallId::from("call_1"));
        assert_eq!(plugin, "gate");
        assert_eq!(reason, "writes are off today");
        assert!(
            committed(&keeps).iter().all(|event| !matches!(
                event.payload,
                servo_agent_sdk::EventPayload::ToolStarted { .. }
            )),
            "nothing ran, so nothing started"
        );
        let asked = provider.asked();
        let second = asked.last().expect("two requests");
        assert_eq!(
            results_in(second),
            vec![String::from("denied by gate: writes are off today")],
            "the model is told who refused its call and why"
        );
    }

    /// A plugin that ends a turn before it starts leaves the log a valid
    /// conversation: an input nobody answered is one the next request would have to
    /// explain, so there is no input at all and the turn says who ended it.
    #[tokio::test]
    async fn a_plugin_that_stops_a_turn_before_it_starts_leaves_no_message_behind() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("never asked", FinishReason::STOP)]);
        let hooks = vec![pointed(
            "curfew",
            servo_agent_sdk::HookPoint::TurnStart,
            |_event: &mut servo_agent_sdk::HookEvent<'_>| {
                Ok(servo_agent_sdk::HookOutcome::Stop {
                    reason: "quiet hours".to_owned(),
                })
            },
        )];
        let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("a stopped turn is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Stopped);
        assert_eq!(
            turn.stopped_by,
            Some(servo_agent_sdk::StoppedBy {
                plugin: "curfew".to_owned(),
                reason: "quiet hours".to_owned(),
            }),
            "the turn a caller is handed says who ended it, as the log does"
        );
        assert!(provider.asked().is_empty(), "the model was never asked");
        assert!(
            committed_of(&keeps, on_input).is_empty(),
            "a turn that never began commits no input"
        );
        let closing = committed_of(&keeps, on_closing);
        let [
            servo_agent_sdk::EventPayload::TurnFinished {
                reason, stopped_by, ..
            },
        ] = &closing[..]
        else {
            panic!("one ending: {closing:?}");
        };
        assert_eq!(*reason, servo_agent_sdk::TurnReason::Stopped);
        let stopped_by = stopped_by
            .as_ref()
            .expect("the log says who ended the turn");
        assert_eq!(stopped_by.plugin, "curfew");
        assert_eq!(stopped_by.reason, "quiet hours");
    }

    /// The `user.message` hooks run before the input is committed, so one that ends
    /// the turn leaves no half-recorded message behind.
    #[tokio::test]
    async fn a_user_message_hook_that_ends_the_turn_leaves_no_message_behind() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("never asked", FinishReason::STOP)]);
        let hooks = vec![pointed(
            "filter",
            servo_agent_sdk::HookPoint::UserMessage,
            |event: &mut servo_agent_sdk::HookEvent<'_>| {
                let servo_agent_sdk::HookEvent::UserMessage { input } = event else {
                    panic!("asked at another point");
                };
                assert_eq!(*input, "hello");
                Ok(servo_agent_sdk::HookOutcome::Stop {
                    reason: "nothing to say to that".to_owned(),
                })
            },
        )];
        let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("a stopped turn is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Stopped);
        assert_eq!(
            turn.stopped_by.as_ref().map(|who| who.plugin.as_str()),
            Some("filter")
        );
        assert!(provider.asked().is_empty(), "the model was never asked");
        assert!(
            committed_of(&keeps, on_input).is_empty(),
            "the input was never committed"
        );
        assert_eq!(committed_of(&keeps, on_closing).len(), 1);
    }

    #[tokio::test]
    async fn a_user_message_veto_runs_before_turn_start_hooks() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let (blocker, heard_blocker) =
            configured("command#0", servo_agent_sdk::HookPoint::UserMessage, |_| {
                servo_agent_sdk::HookOutcome::Block {
                    reason: "refused".to_owned(),
                }
            });
        let (starter, heard_starter) =
            configured("command#1", servo_agent_sdk::HookPoint::TurnStart, |_| {
                servo_agent_sdk::HookOutcome::Continue
            });
        let mut session = configured_session(
            &cwd,
            &keeps,
            Arc::new(UnusedProvider),
            vec![starter, blocker],
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Never),
        );

        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("a blocked turn is a completed turn");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Stopped);
        assert_eq!(take_seen(&heard_blocker).len(), 1);
        assert!(
            take_seen(&heard_starter).is_empty(),
            "turn.start must not run for a prompt the user_message hook blocks"
        );
    }

    #[tokio::test]
    async fn cancellation_during_preparation_runs_interrupt_before_turn_end() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut hooks = Vec::new();
        configured_into(
            &mut hooks,
            &seen,
            "command#0",
            servo_agent_sdk::HookPoint::Interrupt,
            |_| servo_agent_sdk::HookOutcome::Continue,
        );
        configured_into(
            &mut hooks,
            &seen,
            "command#1",
            servo_agent_sdk::HookPoint::TurnEnd,
            |_| servo_agent_sdk::HookOutcome::Continue,
        );
        let mut session = configured_session(
            &cwd,
            &keeps,
            Plays::gated([saying("never", FinishReason::STOP)]),
            hooks,
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Never),
        );
        let cancel = CancellationToken::new();
        let mut sending = Box::pin(session.send("hello", &cancel));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::select! {
                result = &mut sending => panic!("the turn finished during preparation: {result:?}"),
                () = async {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    cancel.cancel();
                } => {}
            }
            sending.await
        })
        .await
        .expect("cancellation unblocked the turn")
        .expect("a cancelled turn is a completed turn");
        let seen = take_seen(&seen);
        assert_eq!(
            points(&seen),
            [
                servo_agent_sdk::HookPoint::Interrupt,
                servo_agent_sdk::HookPoint::TurnEnd,
            ],
            "preparation cancellation follows the interrupt lifecycle"
        );
        assert_eq!(seen[0].source.as_deref(), Some("turn"));
    }

    /// A harness wake is conversation for the model, but no person typed it:
    /// it closes no user hooks, takes no user identity, and records a developer
    /// message instead of a user one.
    #[tokio::test]
    async fn a_developer_turn_skips_user_hooks_and_commits_a_developer_message() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("woken reply", FinishReason::STOP)]);
        let turn_starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let user_hooks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let started = Arc::clone(&turn_starts);
        let user = Arc::clone(&user_hooks);
        let hooks = vec![
            pointed(
                "watcher",
                servo_agent_sdk::HookPoint::TurnStart,
                move |event: &mut servo_agent_sdk::HookEvent<'_>| {
                    assert!(matches!(
                        event,
                        servo_agent_sdk::HookEvent::TurnStart { .. }
                    ));
                    started.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(servo_agent_sdk::HookOutcome::Continue)
                },
            ),
            pointed(
                "filter",
                servo_agent_sdk::HookPoint::UserMessage,
                move |_event: &mut servo_agent_sdk::HookEvent<'_>| {
                    user.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(servo_agent_sdk::HookOutcome::Stop {
                        reason: "a person did not say this".to_owned(),
                    })
                },
            ),
        ];
        let mut set = settings(&cwd);
        set.hooks = hooks;
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

        let trigger = servo_agent_sdk::WakeTrigger::BackgroundJobs { count: 1 };
        let turn = session
            .send_developer_as(
                servo_agent_sdk::TurnId::from("turn_wake"),
                "a job settled",
                Some(trigger.clone()),
                &CancellationToken::new(),
            )
            .await
            .expect("the wake runs");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        assert_eq!(
            turn_starts.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "turn lifecycle hooks still run"
        );
        assert_eq!(
            user_hooks.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "user hooks never see a harness wake"
        );
        assert_eq!(
            committed_of(&keeps, on_input).len(),
            0,
            "the wake is not a user message"
        );
        let developer = committed_of(&keeps, |payload| {
            matches!(
                payload,
                servo_agent_sdk::EventPayload::DeveloperMessage { .. }
            )
        });
        assert!(
            matches!(
                developer.as_slice(),
                [servo_agent_sdk::EventPayload::DeveloperMessage { content, trigger: event_trigger, .. }]
                    if content == "a job settled" && *event_trigger == Some(trigger.clone())
            ),
            "one developer message names the wake: {developer:?}"
        );
        assert_eq!(provider.asked().len(), 1);
        assert!(matches!(
            provider.asked()[0].messages.as_slice(),
            [Message::Developer { content }] if content == "a job settled"
        ));
    }

    /// A wake that runs before the person says anything must not consume the
    /// session's one generated title.
    #[tokio::test]
    async fn a_developer_turn_leaves_the_first_user_message_to_title_the_session() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let main = Plays::new([
            saying("woken reply", FinishReason::STOP),
            saying("human reply", FinishReason::STOP),
        ]);
        let summarizer = Plays::new([saying("Human title", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
        let mut session = session_with_settings(&cwd, &keeps, set, main);
        session.set_auto_title(true);

        session
            .send_developer_as(
                servo_agent_sdk::TurnId::from("turn_wake"),
                "a job settled",
                None,
                &CancellationToken::new(),
            )
            .await
            .expect("the wake runs");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            generated(&keeps).is_empty(),
            "a harness wake does not title the session"
        );
        assert!(summarizer.asked().is_empty());

        session
            .send("a person speaking", &CancellationToken::new())
            .await
            .expect("the human turn runs");
        until_titled(&keeps).await;
        assert_eq!(generated(&keeps), vec!["Human title".to_owned()]);
        assert_eq!(summarizer.asked().len(), 1);
    }

    /// A `model.request` hook runs after the input is committed, so a turn it stops
    /// still ends with a reason: a plugin that caps requests says so on the turn
    /// whose request it refused.
    #[tokio::test]
    async fn a_model_request_hook_that_ends_the_turn_still_commits_the_input() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("never asked", FinishReason::STOP)]);
        let hooks = vec![pointed(
            "budget",
            servo_agent_sdk::HookPoint::ModelRequest,
            |_event: &mut servo_agent_sdk::HookEvent<'_>| {
                Ok(servo_agent_sdk::HookOutcome::Stop {
                    reason: "out of budget".to_owned(),
                })
            },
        )];
        let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("a stopped turn is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Stopped);
        assert_eq!(
            turn.stopped_by,
            Some(servo_agent_sdk::StoppedBy {
                plugin: "budget".to_owned(),
                reason: "out of budget".to_owned(),
            }),
            "a stop after the input was committed says who ended the turn too"
        );
        assert_eq!(
            committed_of(&keeps, on_input).len(),
            1,
            "the input was already in the log"
        );
        assert!(
            committed_of(&keeps, on_request).is_empty(),
            "a request a hook refused is never recorded as sent"
        );
        assert!(provider.asked().is_empty(), "the model was never asked");
        let closing = committed_of(&keeps, on_closing);
        let [servo_agent_sdk::EventPayload::TurnFinished { stopped_by, .. }] = &closing[..] else {
            panic!("one ending: {closing:?}");
        };
        assert_eq!(
            stopped_by.as_ref().map(|who| who.reason.as_str()),
            Some("out of budget")
        );
    }

    /// A `model.response` hook is where a turn gets cancelled, and a reply with no
    /// calls has no call to stop in front of it: finishing it as completed would
    /// lose the interrupt.
    #[tokio::test]
    async fn a_model_response_hook_that_cancels_the_turn_ends_it_interrupted() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let cancel = CancellationToken::new();
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let hooks = vec![pointed(
            "watcher",
            servo_agent_sdk::HookPoint::ModelResponse,
            {
                let cancel = cancel.clone();
                let seen = Arc::clone(&seen);
                move |event: &mut servo_agent_sdk::HookEvent<'_>| {
                    let servo_agent_sdk::HookEvent::ModelResponse { reply } = event else {
                        panic!("asked at another point");
                    };
                    seen.lock()
                        .expect("no test poisons the lock")
                        .push(reply.text.clone());
                    cancel.cancel();
                    Ok(servo_agent_sdk::HookOutcome::Continue)
                }
            },
        )];
        let provider = Plays::new([saying("a whole thought", FinishReason::STOP)]);
        let mut session = session_watched(&cwd, &keeps, provider, hooks);
        let turn = session
            .send("think", &cancel)
            .await
            .expect("an interrupted turn is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Interrupted);
        assert_eq!(turn.stopped_by, None, "a cancel is no plugin's stop");
        assert_eq!(
            seen.lock().expect("no test poisons the lock").as_slice(),
            ["a whole thought"],
            "the hook saw the reply before the turn ended"
        );
        let replies = committed_of(&keeps, on_reply);
        assert!(
            matches!(
                &replies[0],
                servo_agent_sdk::EventPayload::ModelResponse {
                    interrupted: false,
                    text,
                    ..
                } if text == "a whole thought"
            ),
            "the reply arrived whole, so only the turn was cut: {replies:?}"
        );
        assert_eq!(
            committed_of(&keeps, on_closing).len(),
            1,
            "the turn ends once"
        );
    }

    /// A reply that hit the output limit ends the turn with a warning: continuing is
    /// the model's or the person's choice, and the log has to say why it stopped.
    #[tokio::test]
    async fn a_reply_that_hit_the_output_limit_is_recorded_with_a_warning() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("a long beginning", FinishReason::LENGTH)]);
        let mut session = session_with(&cwd, &keeps, provider);
        let turn = session
            .send("write an essay", &CancellationToken::new())
            .await
            .expect("a truncated reply is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        let warnings = committed_of(&keeps, on_warning);
        let [servo_agent_sdk::EventPayload::Warning { code, message }] = &warnings[..] else {
            panic!("one warning: {warnings:?}");
        };
        assert_eq!(code, "truncated");
        assert!(message.contains("output token limit"), "{message}");
    }

    /// The warnings a session committed, as `(code, message)` in order.
    fn warnings_in(keeps: &Keeps) -> Vec<(String, String)> {
        committed_of(keeps, on_warning)
            .into_iter()
            .map(|payload| match payload {
                servo_agent_sdk::EventPayload::Warning { code, message } => (code, message),
                other => panic!("a warning was expected: {other:?}"),
            })
            .collect()
    }

    /// The messages of the warnings with one code.
    fn messages_of(warnings: &[(String, String)], code: &str) -> Vec<String> {
        warnings
            .iter()
            .filter(|(seen, _)| seen == code)
            .map(|(_, message)| message.clone())
            .collect()
    }

    /// A reply the endpoint says was served by `model` on the backend
    /// `fingerprint`, either of which a gateway may leave out.
    fn served_reply(
        model: Option<&str>,
        fingerprint: Option<&str>,
    ) -> Vec<super::Result<ModelDelta>> {
        vec![
            Ok(ModelDelta::Text {
                text: "an answer".to_owned(),
            }),
            Ok(ModelDelta::Served(servo_agent_sdk::ServedBy {
                model: model.map(str::to_owned),
                system_fingerprint: fingerprint.map(str::to_owned),
                service_tier: None,
            })),
            finishing(FinishReason::STOP),
        ]
    }

    /// One turn per reply, on a session that asks `requested` for its model and
    /// caches the way `caching` says; what it warned, in order.
    async fn warnings_across(
        requested: &str,
        caching: crate::config::CacheMode,
        replies: Vec<Vec<super::Result<ModelDelta>>>,
    ) -> Vec<(String, String)> {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.model = requested.to_owned();
        set.reasoning.caching = caching;
        let turns = replies.len();
        let mut session = session_with_settings(&cwd, &keeps, set, Plays::new(replies));
        for _ in 0..turns {
            session
                .send("again", &CancellationToken::new())
                .await
                .expect("a served reply is a reply");
        }
        warnings_in(&keeps)
    }

    /// A refusal is the model's answer, so the turn completes with the words it
    /// gave, and the log says the request was declined rather than answered.
    #[tokio::test]
    async fn a_refusal_warns_and_the_turn_completes_with_the_refusal_text() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("I cannot help with that", FinishReason::REFUSAL)]);
        let mut session = session_with(&cwd, &keeps, provider);
        let turn = session
            .send("do the thing", &CancellationToken::new())
            .await
            .expect("a refusal is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        let warnings = warnings_in(&keeps);
        assert_eq!(
            warnings,
            [(
                "refusal".to_owned(),
                "the model declined the request".to_owned()
            )],
            "the refusal text is the reply, so the warning does not repeat it"
        );
        let replies = committed_of(&keeps, on_reply);
        assert!(
            matches!(
                &replies[0],
                servo_agent_sdk::EventPayload::ModelResponse { text, .. }
                    if text == "I cannot help with that"
            ),
            "{replies:?}"
        );
    }

    #[tokio::test]
    async fn a_content_filter_ending_warns_that_the_endpoint_filtered_the_reply() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("half an ans", "content_filter")]);
        let mut session = session_with(&cwd, &keeps, provider);
        let turn = session
            .send("ask", &CancellationToken::new())
            .await
            .expect("a filtered reply is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        assert_eq!(
            warnings_in(&keeps),
            [(
                "content_filter".to_owned(),
                "the endpoint's content filter ended the reply".to_owned()
            )]
        );
    }

    #[tokio::test]
    async fn an_ending_servo_does_not_know_is_named_verbatim_in_a_warning() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("an answer", "insufficient_system_resource")]);
        let mut session = session_with(&cwd, &keeps, provider);
        session
            .send("ask", &CancellationToken::new())
            .await
            .expect("an unknown ending is not a failure");

        assert_eq!(
            warnings_in(&keeps),
            [(
                "finish_reason".to_owned(),
                "the reply ended with `insufficient_system_resource`, which servo does not know"
                    .to_owned()
            )]
        );
        let replies = committed_of(&keeps, on_reply);
        assert!(
            matches!(
                &replies[0],
                servo_agent_sdk::EventPayload::ModelResponse { text, .. } if text == "an answer"
            ),
            "the text is still recorded: {replies:?}"
        );
    }

    /// The warning is about the ending, not about whether the reply asked for
    /// work: a call in a reply that ended oddly runs exactly as it would have.
    #[tokio::test]
    async fn a_call_in_a_reply_with_an_unknown_ending_still_runs() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut odd = running("printf 'ran'");
        odd.pop();
        odd.push(finishing("content_filter"));
        let provider = Plays::new([odd, saying("done", FinishReason::STOP)]);
        let mut session = session_with(&cwd, &keeps, provider.clone());
        let turn = session
            .send("run it", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        assert_eq!(
            provider.asked().len(),
            2,
            "the call ran and the model was asked again"
        );
        assert_eq!(committed_of(&keeps, on_result).len(), 1, "the call ran");
        let warnings = warnings_in(&keeps);
        let codes: Vec<_> = warnings.iter().map(|(code, _)| code.as_str()).collect();
        assert_eq!(codes, ["content_filter"]);
    }

    /// `stop`, `length`, `tool_calls` and the `error` a broken stream is recorded
    /// with are endings servo knows: only `length` has a warning of its own.
    #[tokio::test]
    async fn the_endings_servo_knows_add_no_ending_warning() {
        for (reason, expected) in [
            (FinishReason::STOP, Vec::new()),
            (FinishReason::TOOL_CALLS, Vec::new()),
            (FinishReason::ERROR, Vec::new()),
            (FinishReason::LENGTH, vec!["truncated"]),
        ] {
            let cwd = std::env::temp_dir();
            let keeps = Keeps::default();
            let provider = Plays::new([saying("an answer", reason)]);
            let mut session = session_with(&cwd, &keeps, provider);
            session
                .send("ask", &CancellationToken::new())
                .await
                .expect("a known ending is not a failure");

            let warnings = warnings_in(&keeps);
            let codes: Vec<_> = warnings.iter().map(|(code, _)| code.as_str()).collect();
            assert_eq!(codes, expected, "ending `{reason}`");
        }
    }

    #[tokio::test]
    async fn a_served_model_that_matches_the_request_says_nothing() {
        use crate::config::CacheMode::Prefix;
        for (requested, served) in [
            ("gpt-5", "gpt-5"),
            // A dated snapshot answering to its alias, in each way builds are
            // numbered.
            ("gpt-5", "gpt-5-2025-08-07"),
            ("gpt-4", "gpt-4-0613"),
            ("gemini-2.0-flash", "gemini-2.0-flash-001"),
            ("claude-sonnet-4", "claude-sonnet-4-20250514"),
            ("gpt-4", "gpt-4-1106-preview"),
            // A tagged extension.
            ("llama3", "llama3:8b"),
            ("claude-sonnet", "claude-sonnet@20250929"),
            // A gateway that returns the short name for a qualified request.
            ("gpt-5-2025-08-07", "gpt-5"),
            ("llama3:8b", "llama3"),
        ] {
            let warnings =
                warnings_across(requested, Prefix, vec![served_reply(Some(served), None)]).await;
            assert!(
                messages_of(&warnings, "served_model").is_empty(),
                "requested `{requested}` served `{served}`: {warnings:?}"
            );
        }
    }

    #[tokio::test]
    async fn an_unrelated_served_model_is_named_once_per_distinct_value() {
        use crate::config::CacheMode::Prefix;
        let warnings = warnings_across(
            "gpt-5",
            Prefix,
            vec![
                served_reply(Some("some-router-alias"), None),
                served_reply(Some("some-router-alias"), None),
                served_reply(Some("another-alias"), None),
                served_reply(Some("some-router-alias"), None),
            ],
        )
        .await;

        assert_eq!(
            messages_of(&warnings, "served_model"),
            [
                "the endpoint served `some-router-alias` for the requested `gpt-5`",
                "the endpoint served `another-alias` for the requested `gpt-5`",
            ]
        );
    }

    /// A `-` also separates one model of a family from another, so only a build
    /// number after it, three digits or more, keeps the name the same model.
    #[tokio::test]
    async fn another_model_of_the_family_is_named_whichever_name_is_longer() {
        use crate::config::CacheMode::Prefix;
        for (requested, served) in [
            ("gpt-5", "gpt-5-mini"),
            ("gpt-5-mini", "gpt-5"),
            ("gpt-4o", "gpt-4o-mini-2024-07-18"),
            ("claude-3", "claude-3-5-sonnet"),
            ("gpt-4", "gpt-4-32k"),
            ("model", "model-12"),
            ("model", "model-"),
            ("model", "model-123b"),
        ] {
            let warnings =
                warnings_across(requested, Prefix, vec![served_reply(Some(served), None)]).await;
            assert_eq!(
                messages_of(&warnings, "served_model").len(),
                1,
                "requested `{requested}` served `{served}`: {warnings:?}"
            );
        }
    }

    /// A prefix with no separator after it is another model, not an extension of
    /// the requested one.
    #[tokio::test]
    async fn a_served_model_that_merely_starts_with_the_requested_id_is_named() {
        use crate::config::CacheMode::Prefix;
        let warnings =
            warnings_across("gpt-5", Prefix, vec![served_reply(Some("gpt-50"), None)]).await;
        assert_eq!(
            messages_of(&warnings, "served_model").len(),
            1,
            "{warnings:?}"
        );
    }

    #[tokio::test]
    async fn a_reply_that_names_no_served_model_says_nothing() {
        use crate::config::CacheMode::Prefix;
        let warnings = warnings_across(
            "gpt-5",
            Prefix,
            vec![
                served_reply(None, Some("fp_a")),
                saying("no record at all", FinishReason::STOP),
            ],
        )
        .await;
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[tokio::test]
    async fn the_first_fingerprint_and_a_repeated_one_say_nothing() {
        use crate::config::CacheMode::Prefix;
        let warnings = warnings_across(
            "gpt-5",
            Prefix,
            vec![
                served_reply(None, Some("fp_a")),
                served_reply(None, Some("fp_a")),
            ],
        )
        .await;
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[tokio::test]
    async fn a_changed_fingerprint_warns_once_that_the_cached_prefix_may_be_lost() {
        use crate::config::CacheMode::Prefix;
        let warnings = warnings_across(
            "gpt-5",
            Prefix,
            vec![
                served_reply(None, Some("fp_a")),
                served_reply(None, Some("fp_b")),
                served_reply(None, Some("fp_b")),
            ],
        )
        .await;

        assert_eq!(
            messages_of(&warnings, "prompt_cache"),
            [
                "the endpoint's backend changed (`fp_a` to `fp_b`), so the cached prefix may \
                 not be reused"
            ]
        );
    }

    /// A model with no prompt cache has no prefix to lose, so a swapped backend is
    /// not worth a line; the new fingerprint is still the one remembered, so a
    /// later mode that does cache compares against the backend last seen.
    #[tokio::test]
    async fn a_changed_fingerprint_is_silent_when_the_model_has_no_cache_but_is_still_remembered() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.reasoning.caching = crate::config::CacheMode::None;
        let provider = Plays::new([
            served_reply(None, Some("fp_a")),
            served_reply(None, Some("fp_b")),
        ]);
        let mut session = session_with_settings(&cwd, &keeps, set, provider);
        for _ in 0..2 {
            session
                .send("again", &CancellationToken::new())
                .await
                .expect("a served reply is a reply");
        }

        assert!(warnings_in(&keeps).is_empty());
        assert_eq!(session.last_fingerprint.as_deref(), Some("fp_b"));
    }

    /// A reply that carries no fingerprint says nothing about the backend, so it
    /// does not make the next one look like a first sighting.
    #[tokio::test]
    async fn a_reply_without_a_fingerprint_does_not_reset_the_remembered_one() {
        use crate::config::CacheMode::Prefix;
        let warnings = warnings_across(
            "gpt-5",
            Prefix,
            vec![
                served_reply(None, Some("fp_a")),
                served_reply(None, None),
                saying("bare", FinishReason::STOP),
                served_reply(None, Some("fp_b")),
            ],
        )
        .await;

        assert_eq!(
            messages_of(&warnings, "prompt_cache"),
            [
                "the endpoint's backend changed (`fp_a` to `fp_b`), so the cached prefix may \
                 not be reused"
            ]
        );
    }

    /// A gateway that balances between backends changes the fingerprint on every
    /// reply, so each new value is reported once in a session.
    #[tokio::test]
    async fn alternating_backends_warn_once_for_each_new_fingerprint() {
        use crate::config::CacheMode::Prefix;
        let replies = ["fp_a", "fp_b", "fp_a", "fp_b", "fp_a", "fp_c"]
            .into_iter()
            .map(|fingerprint| served_reply(None, Some(fingerprint)))
            .collect();

        let warnings = warnings_across("gpt-5", Prefix, replies).await;

        let changed = |from: &str, to: &str| {
            format!(
                "the endpoint's backend changed (`{from}` to `{to}`), so the cached prefix may \
                 not be reused"
            )
        };
        assert_eq!(
            messages_of(&warnings, "prompt_cache"),
            [
                changed("fp_a", "fp_b"),
                changed("fp_b", "fp_a"),
                changed("fp_a", "fp_c"),
            ]
        );
    }

    /// Another model answers from another backend, so its first fingerprint is a
    /// first sighting and not a change.
    #[tokio::test]
    async fn a_model_switch_forgets_the_last_fingerprint() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            served_reply(None, Some("fp_a")),
            served_reply(None, Some("fp_z")),
            served_reply(None, Some("fp_y")),
        ]);
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(DialectModels(provider.clone())));
        let mut session = session_with_settings(&cwd, &keeps, set, provider);

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("the turn runs");
        session
            .set_model("plain/model")
            .await
            .expect("the switch resolves");
        session
            .send("second", &CancellationToken::new())
            .await
            .expect("the turn runs");
        let after_switch = warnings_in(&keeps);
        session
            .send("third", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert!(
            messages_of(&after_switch, "prompt_cache").is_empty(),
            "{after_switch:?}"
        );
        assert_eq!(
            messages_of(&warnings_in(&keeps), "prompt_cache"),
            [
                "the endpoint's backend changed (`fp_z` to `fp_y`), so the cached prefix may \
                 not be reused"
            ],
            "a change on the new model is still reported"
        );
    }

    #[tokio::test]
    async fn a_reload_forgets_the_last_fingerprint() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let provider = Plays::new([
            served_reply(None, Some("fp_a")),
            served_reply(None, Some("fp_b")),
        ]);
        let mut session = reloading_to(
            cwd.path(),
            &keeps,
            reasoning_profile(Some("high"), &["low", "high"]),
            provider.clone(),
        );
        session.provider = provider;

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("the turn runs");
        session.reload().await.expect("the reload succeeds");
        session
            .send("second", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let warnings = warnings_in(&keeps);
        assert!(
            messages_of(&warnings, "prompt_cache").is_empty(),
            "{warnings:?}"
        );
    }

    /// A stream that breaks off is retried, and a reply that never says why it
    /// stopped is a broken stream: after the attempts are spent the turn fails and
    /// what did arrive is still recorded.
    #[tokio::test]
    async fn a_reply_that_never_says_why_it_stopped_is_retried_and_then_fails_the_turn() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let cut_short = || {
            vec![Ok(ModelDelta::Text {
                text: "half a thought".to_owned(),
            })]
        };
        let provider = Plays::new([
            cut_short(),
            cut_short(),
            cut_short(),
            cut_short(),
            cut_short(),
            cut_short(),
        ]);
        let mut session = session_with(&cwd, &keeps, provider.clone());
        let error = session
            .send("think", &CancellationToken::new())
            .await
            .expect_err("the reply ended before saying why it stopped");

        assert!(
            error
                .to_string()
                .contains("ended before saying why it stopped"),
            "{error}"
        );
        assert_eq!(
            provider.asked().len(),
            6,
            "a stream error is worth another attempt, up to the policy's ceiling"
        );
        assert_eq!(
            committed_of(&keeps, on_retry).len(),
            5,
            "every retry is recorded, not just the last one"
        );
        let replies = committed_of(&keeps, on_reply);
        assert!(
            matches!(
                &replies[0],
                servo_agent_sdk::EventPayload::ModelResponse {
                    interrupted: true,
                    text,
                    finish_reason,
                    ..
                } if text == "half a thought" && finish_reason.as_str() == FinishReason::ERROR
            ),
            "what arrived is recorded as the reply that failed: {replies:?}"
        );
        let closing = committed_of(&keeps, on_closing);
        assert!(matches!(
            &closing[0],
            servo_agent_sdk::EventPayload::TurnFinished {
                reason: servo_agent_sdk::TurnReason::Error,
                ..
            }
        ));
    }

    /// A turn cancelled while the model is still talking keeps what it said: a
    /// resume showing a turn that produced nothing would describe a turn that never
    /// happened.
    #[tokio::test]
    async fn a_turn_cancelled_while_the_model_is_talking_keeps_what_it_said() {
        struct TalksUntilCancelled;

        #[async_trait]
        impl Provider for TalksUntilCancelled {
            fn id(&self) -> &str {
                "test"
            }

            fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
                Ok(WireRequest {
                    body: b"{}".to_vec(),
                })
            }

            fn encoder_version(&self) -> u32 {
                0
            }

            async fn send(
                &self,
                _wire: WireRequest,
                cancel: CancellationToken,
            ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
                let mut said = false;
                Ok(Box::pin(futures::stream::poll_fn(
                    move |_cx: &mut std::task::Context<'_>| {
                        if !said {
                            said = true;
                            return std::task::Poll::Ready(Some(Ok(ModelDelta::Text {
                                text: "half a".to_owned(),
                            })));
                        }
                        // The person stopped the turn while the model was still
                        // talking, so nothing more will arrive.
                        cancel.cancel();
                        std::task::Poll::Pending
                    },
                )))
            }
        }

        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut session = session_with(&cwd, &keeps, Arc::new(TalksUntilCancelled));
        let turn = session
            .send("explain", &CancellationToken::new())
            .await
            .expect("an interrupted turn is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Interrupted);
        let replies = committed_of(&keeps, on_reply);
        assert!(
            matches!(
                &replies[0],
                servo_agent_sdk::EventPayload::ModelResponse {
                    interrupted: true,
                    text,
                    ..
                } if text == "half a"
            ),
            "the part the model said is kept: {replies:?}"
        );
    }

    /// A failure worth another attempt is retried and the retry is on the wire, so a
    /// person can see the endpoint is struggling rather than the turn being slow.
    #[tokio::test]
    async fn a_retryable_failure_is_tried_again_and_recorded() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            vec![Err(super::Error::Status {
                status: 503,
                message: "the endpoint is busy".to_owned(),
                retry_after_ms: None,
                api_error: None,
            })],
            saying("done", FinishReason::STOP),
        ]);
        let mut session = session_with(&cwd, &keeps, provider.clone());
        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the second attempt answers");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        assert_eq!(
            committed_of(&keeps, on_request).len(),
            2,
            "the same request is sent again"
        );
        let retries = committed_of(&keeps, on_retry);
        let [
            servo_agent_sdk::EventPayload::ModelRetry {
                attempt,
                error_kind,
                status,
                retry_in_ms,
                ..
            },
        ] = &retries[..]
        else {
            panic!("one retry: {retries:?}");
        };
        assert_eq!(*attempt, 1, "the attempt that failed is the first one");
        assert_eq!(error_kind.as_str(), "http_status");
        assert_eq!(*status, Some(503));
        assert_eq!(*retry_in_ms, 0, "the test policy does not wait");
    }

    /// A resume rebuilds the conversation from the log, so the next request cites
    /// what the previous process recorded rather than starting over.
    #[tokio::test]
    async fn a_resumed_session_continues_the_conversation_the_log_recorded() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            running("printf 'previous'"),
            saying("done", FinishReason::STOP),
        ]);
        let mut first = session_with(&cwd, &keeps, provider);
        first
            .send("do it", &CancellationToken::new())
            .await
            .expect("the first turn runs");
        let stored = crate::recover::StoredLog::new(committed(&keeps));
        let before: Vec<String> = committed_of(&keeps, on_input)
            .into_iter()
            .filter_map(|payload| match payload {
                servo_agent_sdk::EventPayload::UserMessage { msg_id, .. } => {
                    Some(msg_id.to_string())
                }
                _ => None,
            })
            .collect();
        drop(first);

        let keeps = Keeps::default();
        let provider = Plays::new([saying("continuing", FinishReason::STOP)]);
        let mut resumed = Session::resume(
            settings(&cwd),
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            provider.clone(),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
            &stored,
            ResumeFindings {
                left_behind: vec![
                    Reaped::Unverified {
                        pid: 42,
                        reason: "the process table could not be read".to_owned(),
                    },
                    Reaped::Gone,
                ],
                ..ResumeFindings::default()
            },
        );
        let opened = committed_of(&keeps, on_resumed);
        let [
            servo_agent_sdk::EventPayload::SessionResumed {
                recovered_events,
                dropped_bytes,
                model,
                provider: named,
                ..
            },
        ] = &opened[..]
        else {
            panic!("one resume: {opened:?}");
        };
        assert_eq!(
            *recovered_events,
            stored.events.len() as u64,
            "the record says how much of the log was recovered"
        );
        assert_eq!(*dropped_bytes, 0, "nothing was torn off the tail");
        assert_eq!(
            (model.as_deref(), named.as_deref()),
            (None, None),
            "a resume that changed nothing says nothing about the model"
        );
        let reaped = committed_of(&keeps, |payload: &servo_agent_sdk::EventPayload| {
            matches!(payload, servo_agent_sdk::EventPayload::CommandReaped { .. })
        });
        assert!(
            matches!(
                &reaped[..],
                [servo_agent_sdk::EventPayload::CommandReaped {
                    pid: 42,
                    reason: Some(reason),
                    ..
                }] if reason.contains("could not be read")
            ),
            "the record that could not be settled is kept, and a gone one says nothing: {reaped:?}"
        );

        resumed
            .send("go on", &CancellationToken::new())
            .await
            .expect("the resumed turn runs");
        let asked = provider.asked();
        assert_eq!(asked.len(), 1, "the resumed turn asks the model once");
        let messages = &asked[0].messages;
        assert!(
            messages.iter().any(|message| matches!(
                message,
                Message::User { content, .. }
                    if content.iter().any(|part| matches!(
                        part,
                        servo_agent_sdk::ContentPart::Text { text } if text == "do it"
                    ))
            )),
            "the earlier input is cited: {messages:?}"
        );
        let results = results_in(&asked[0]);
        assert_eq!(
            results.len(),
            1,
            "the result of the call it ran is cited: {results:?}"
        );
        assert!(results[0].contains("previous"), "{results:?}");
        let after: Vec<String> = committed_of(&keeps, on_input)
            .into_iter()
            .filter_map(|payload| match payload {
                servo_agent_sdk::EventPayload::UserMessage { msg_id, .. } => {
                    Some(msg_id.to_string())
                }
                _ => None,
            })
            .collect();
        assert_eq!(after.len(), 1, "only the new input is committed");
        assert!(
            !before.contains(&after[0]),
            "a resumed session does not reuse a message id: {after:?}"
        );
    }

    /// A session below the resumed one, with the verdicts the opening reached for
    /// the commands it left running.
    fn below(id: &str, reaped: Vec<Reaped>, children: Vec<crate::Descendant>) -> crate::Descendant {
        crate::Descendant {
            id: servo_agent_sdk::SessionId::from(id),
            interrupted: true,
            reaped,
            unsettled: false,
            children,
        }
    }

    /// What a `command.reaped` says, without its timestamp.
    fn reaped_in(
        keeps: &Keeps,
    ) -> Vec<(
        u32,
        servo_agent_sdk::ReapOutcome,
        Option<String>,
        Option<String>,
    )> {
        committed(keeps)
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::CommandReaped {
                    pid,
                    outcome,
                    reason,
                    session_id,
                } => Some((pid, outcome, reason, session_id.map(|id| id.to_string()))),
                _ => None,
            })
            .collect()
    }

    /// The resumed session's log is the one the person and the model read, so what
    /// the sessions below it left running is written there, against the session
    /// that left it, at every depth: the middle levels do not have to be opened to
    /// learn that a grandchild's command was stopped.
    #[tokio::test]
    async fn a_resume_records_what_the_sessions_below_it_left_running() {
        use servo_agent_sdk::ReapOutcome::{Stopped, Unverified};
        let cwd = std::env::temp_dir();
        let stored = crate::recover::StoredLog::new(Vec::new());
        let keeps = Keeps::default();
        let unverified = |pid| Reaped::Unverified {
            pid,
            reason: format!("pid {pid} could not be confirmed"),
        };

        let _resumed = Session::resume(
            settings(&cwd),
            reload_prompt("resumed"),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
            &stored,
            ResumeFindings {
                left_behind: vec![Reaped::Stopped { pid: 1 }],
                unsettled: false,
                descendants: vec![
                    below(
                        "c1",
                        vec![Reaped::Stopped { pid: 10 }],
                        vec![below("g1", vec![unverified(20)], Vec::new())],
                    ),
                    below("c2", vec![Reaped::Gone], Vec::new()),
                    below("c3", vec![unverified(30)], Vec::new()),
                ],
            },
        );

        assert_eq!(
            reaped_in(&keeps),
            [
                (1, Stopped, None, None),
                (10, Stopped, None, Some("c1".to_owned())),
                (
                    20,
                    Unverified,
                    Some("pid 20 could not be confirmed".to_owned()),
                    Some("g1".to_owned())
                ),
                (
                    30,
                    Unverified,
                    Some("pid 30 could not be confirmed".to_owned()),
                    Some("c3".to_owned())
                ),
            ],
            "its own first, then each session below it in the order of the tree, and a \
             group that was already gone says nothing"
        );
    }

    /// The order the log is written in is the order a reader meets it: the repair,
    /// then the record of the resume, then what was left running.
    #[tokio::test]
    async fn what_the_sessions_below_left_is_recorded_after_the_resume_itself() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();

        let _resumed = Session::resume(
            settings(&cwd),
            reload_prompt("resumed"),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
            &crate::recover::StoredLog::new(Vec::new()),
            ResumeFindings {
                left_behind: vec![Reaped::Stopped { pid: 1 }],
                unsettled: false,
                descendants: vec![below("c1", vec![Reaped::Stopped { pid: 10 }], Vec::new())],
            },
        );

        let kinds: Vec<&str> = committed(&keeps)
            .iter()
            .map(|event| match &event.payload {
                servo_agent_sdk::EventPayload::SessionResumed { .. } => "session.resumed",
                servo_agent_sdk::EventPayload::CommandReaped {
                    session_id: None, ..
                } => "own",
                servo_agent_sdk::EventPayload::CommandReaped { .. } => "descendant",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["session.resumed", "own", "descendant"]);
    }

    /// A resume with nothing below it commits what it always did.
    #[tokio::test]
    async fn a_resume_with_no_sessions_below_it_records_only_its_own() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();

        let _resumed = Session::resume(
            settings(&cwd),
            reload_prompt("resumed"),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
            &crate::recover::StoredLog::new(Vec::new()),
            ResumeFindings {
                left_behind: vec![Reaped::Stopped { pid: 1 }],
                ..ResumeFindings::default()
            },
        );

        assert_eq!(
            reaped_in(&keeps),
            [(1, servo_agent_sdk::ReapOutcome::Stopped, None, None)]
        );
    }

    /// A child's log as a killed servo left it: a turn that never finished, inside
    /// a bash call whose shim had asked the session to run `delegate`.
    fn a_log_killed_inside_delegate() -> crate::recover::StoredLog {
        use servo_agent_sdk::{BlobRef, EventPayload, FinishReason, ReqId, ToolCall, Usage};
        let payloads = [
            EventPayload::TurnStarted {
                turn_id: servo_agent_sdk::TurnId::from("turn_1"),
            },
            EventPayload::ModelResponse {
                req_id: ReqId::from("req_2"),
                msg_id: MsgId::from("msg_3"),
                reasoning: None,
                text: String::new(),
                tool_calls: vec![ToolCall {
                    call_id: CallId::from("call_a"),
                    name: "bash".to_owned(),
                    arguments_raw: r#"{"command":"delegate it","description":"ask"}"#.to_owned(),
                }],
                finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                usage: Usage::default(),
                latency_ms: 5,
                thought_ms: None,
                raw_blob: BlobRef::new("sha256:raw"),
                interrupted: false,
                reasoning_details: None,
                served: None,
                reasoning_field: None,
            },
            EventPayload::ToolStarted {
                call_id: CallId::from("call_a"),
                description: "ask".to_owned(),
                command: "delegate it".to_owned(),
                timeout_s: 30,
                shell: None,
            },
            EventPayload::CommandInvoked {
                call_id: Some(CallId::from("call_a")),
                invocation_id: servo_agent_sdk::InvocationId::from("inv_1"),
                name: "delegate".to_owned(),
                argv: Vec::new(),
            },
        ];
        crate::recover::StoredLog::new(
            payloads
                .into_iter()
                .enumerate()
                .map(|(index, payload)| {
                    servo_agent_sdk::Event::committed(
                        index as u64 + 1,
                        "2026-12-09T10:00:00.000Z",
                        payload,
                    )
                })
                .collect(),
        )
    }

    /// The repair of a session below the resumed one is the repair a resume gives
    /// any log, with what was found below *it* feeding the note, followed by what
    /// it left running in its own words: the resumed session's log names these
    /// against the child, and the child's names only its own. It is not resumed,
    /// so there is no `session.resumed` in it.
    #[test]
    fn a_session_below_is_repaired_and_records_only_what_it_left_running_itself() {
        use servo_agent_sdk::{EventPayload, ReapOutcome};
        let log = a_log_killed_inside_delegate();
        let keeps = Keeps::default();
        let node = below(
            "c1",
            vec![Reaped::Stopped { pid: 10 }, Reaped::Gone],
            vec![below("g1", vec![Reaped::Stopped { pid: 20 }], Vec::new())],
        );

        node.settle(&log, &Emitter::new(Arc::new(keeps.clone())));

        let written: Vec<servo_agent_sdk::Event> = committed(&keeps);
        let seqs: Vec<u64> = written.iter().filter_map(|event| event.seq).collect();
        assert_eq!(seqs, [5, 6, 7, 8], "numbered on from the log, not from one");
        let payloads: Vec<&EventPayload> = written.iter().map(|event| &event.payload).collect();
        assert!(matches!(payloads[0], EventPayload::CommandFinished { .. }));
        let EventPayload::ToolFinished { output_inline, .. } = payloads[1] else {
            panic!("the call hosting the command is answered: {payloads:?}");
        };
        assert!(
            output_inline.contains("waiting on session g1"),
            "what is below the child is what the child's own note says: {output_inline}"
        );
        assert!(output_inline.contains("was stopped"), "{output_inline}");
        assert!(matches!(
            payloads[2],
            EventPayload::TurnFinished {
                reason: servo_agent_sdk::TurnReason::Interrupted,
                ..
            }
        ));
        assert_eq!(
            reaped_in(&keeps),
            [(10, ReapOutcome::Stopped, None, None)],
            "its own group, with no session named, and neither the grandchild's nor a gone one"
        );
        assert!(
            !written
                .iter()
                .any(|event| matches!(event.payload, EventPayload::SessionResumed { .. })),
            "a session below is repaired, not resumed"
        );
    }

    /// A log with nothing open is left as it is, and a record of what the
    /// session left running is still owed.
    #[test]
    fn a_session_below_with_nothing_to_repair_still_records_what_it_left_running() {
        let log = crate::recover::StoredLog::new(vec![servo_agent_sdk::Event::committed(
            1,
            "2026-12-09T10:00:00.000Z",
            servo_agent_sdk::EventPayload::UserMessage {
                msg_id: MsgId::from("msg_1"),
                content: Vec::new(),
                steered: false,
            },
        )]);
        let keeps = Keeps::default();
        let node = crate::Descendant {
            interrupted: false,
            ..below("c1", vec![Reaped::Stopped { pid: 10 }], Vec::new())
        };

        node.settle(&log, &Emitter::new(Arc::new(keeps.clone())));

        assert_eq!(committed(&keeps).len(), 1, "{:?}", committed(&keeps));
        assert_eq!(
            reaped_in(&keeps),
            [(10, servo_agent_sdk::ReapOutcome::Stopped, None, None)]
        );
    }

    /// `-m` on a resume is a record of its own: the turns before it belong to the
    /// model that made them, so the change is named on the resume that starts it.
    #[tokio::test]
    async fn a_resume_that_changed_the_model_says_so_in_the_log() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("done", FinishReason::STOP)]);
        let mut first = session_with(&cwd, &keeps, provider);
        first
            .send("hello", &CancellationToken::new())
            .await
            .expect("the first turn runs");
        let mut stored = crate::recover::StoredLog::new(committed(&keeps));
        stored.dropped_bytes = 17;
        drop(first);

        let keeps = Keeps::default();
        let mut switched = settings(&cwd);
        switched.model = "other-model".to_owned();
        switched.provider = "other-provider".to_owned();
        let _resumed = Session::resume(
            switched,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
            &stored,
            ResumeFindings::default(),
        );

        let opened = committed_of(&keeps, on_resumed);
        let [
            servo_agent_sdk::EventPayload::SessionResumed {
                dropped_bytes,
                model,
                provider,
                ..
            },
        ] = &opened[..]
        else {
            panic!("one resume: {opened:?}");
        };
        assert_eq!(
            model.as_deref(),
            Some("other-model"),
            "the model this run uses differs from the one the log recorded"
        );
        assert_eq!(
            provider.as_deref(),
            Some("other-provider"),
            "and so does the endpoint"
        );
        assert_eq!(*dropped_bytes, 17, "a torn tail is said out loud");
    }

    /// Two scripted replies that differ in nothing but what the provider says its
    /// prompt cache did with them: the same words, the same calls, the same
    /// prompt size.
    fn cache_script(
        read: Option<u64>,
        written: Option<u64>,
    ) -> Vec<Vec<super::Result<ModelDelta>>> {
        let with = |mut deltas: Vec<super::Result<ModelDelta>>| {
            if let Some(Ok(ModelDelta::Finish { usage, .. })) = deltas.last_mut() {
                *usage = Usage {
                    input_tokens: 120,
                    output_tokens: 4,
                    cached_tokens: read,
                    cache_write_tokens: written,
                    reasoning_tokens: None,
                };
            }
            deltas
        };
        vec![
            with(running("echo one")),
            with(saying("first turn done", FinishReason::STOP)),
            with(running("echo two")),
            with(saying("second turn done", FinishReason::STOP)),
        ]
    }

    /// Run two turns, each with one tool call, and return what the model was
    /// asked each round and the kinds of event the log holds, in order.
    async fn two_turns(
        script: Vec<Vec<super::Result<ModelDelta>>>,
    ) -> (Vec<ModelRequest>, Vec<String>, Vec<Usage>) {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let provider = Plays::new(script);
        let mut session = session_with(cwd.path(), &keeps, provider.clone());
        for task in ["one", "two"] {
            session
                .send(task, &CancellationToken::new())
                .await
                .expect("the turn runs");
        }
        let events = committed(&keeps);
        let kinds = events
            .iter()
            .map(|event| {
                serde_json::to_value(&event.payload).expect("an event serializes")["type"]
                    .as_str()
                    .expect("an event has a type")
                    .to_owned()
            })
            .collect();
        let usages = events
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::ModelResponse { usage, .. } => Some(usage),
                _ => None,
            })
            .collect();
        (provider.asked(), kinds, usages)
    }

    /// A miss changes cost and latency, never what the model reads: whether the
    /// provider reports its cache hit, missed, wrote, or said nothing, the next
    /// request, the events, and the tool calls are the same.
    #[tokio::test]
    async fn what_the_model_reads_does_not_depend_on_whether_the_cache_hit() {
        let hit = two_turns(cache_script(Some(110), Some(10))).await;
        let miss = two_turns(cache_script(Some(0), Some(120))).await;
        let silent = two_turns(cache_script(None, None)).await;

        assert_eq!(hit.0.len(), 4, "every round asked the model once");
        assert_eq!(hit.0, miss.0, "a miss changed a request");
        assert_eq!(
            hit.0, silent.0,
            "a provider with no report changed a request"
        );
        assert_eq!(hit.1, miss.1, "a miss changed the events");
        assert_eq!(hit.1, silent.1);

        // The reports themselves did differ, and reached the log as reported, or
        // this proved nothing.
        assert_eq!(hit.2[0].cached_tokens, Some(110));
        assert_eq!(hit.2[0].cache_write_tokens, Some(10));
        assert_eq!(miss.2[0].cached_tokens, Some(0));
        assert_eq!(silent.2[0].cached_tokens, None);
        assert_ne!(hit.2, miss.2);
    }

    /// What a resume says about the provider's prompt cache: the session first runs
    /// on `first` (and asks one question when `ask` is set, so the log holds a
    /// request), then resumes on `second` in the cache mode given.
    async fn resume_cache_warnings(
        first: &str,
        second: &str,
        mode: crate::config::CacheMode,
        ask: bool,
    ) -> Vec<String> {
        let cwd = std::env::temp_dir();
        let shell = || Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd));
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(&cwd),
            reload_prompt(first),
            Plays::new([saying("done", FinishReason::STOP)]),
            shell(),
            Emitter::new(Arc::new(keeps.clone())),
        );
        if ask {
            session
                .send("hello", &CancellationToken::new())
                .await
                .expect("the first turn runs");
        }
        let stored = crate::recover::StoredLog::new(committed(&keeps));
        drop(session);

        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.reasoning.caching = mode;
        let _resumed = Session::resume(
            set,
            reload_prompt(second),
            Plays::new([]),
            shell(),
            Emitter::new(Arc::new(keeps.clone())),
            &stored,
            ResumeFindings::default(),
        );
        committed_of(&keeps, |payload| {
            matches!(
                payload,
                servo_agent_sdk::EventPayload::Warning { code, .. } if code == "prompt_cache"
            )
        })
        .into_iter()
        .map(|payload| match payload {
            servo_agent_sdk::EventPayload::Warning { message, .. } => message,
            other => panic!("a warning was expected: {other:?}"),
        })
        .collect()
    }

    #[tokio::test]
    async fn a_resume_on_the_same_prompt_says_nothing_about_the_cache() {
        let said =
            resume_cache_warnings("base", "base", crate::config::CacheMode::Prefix, true).await;
        assert!(said.is_empty(), "{said:?}");
    }

    #[tokio::test]
    async fn a_resume_on_another_prompt_says_the_cache_starts_cold() {
        let said = resume_cache_warnings(
            "base",
            "base, a day later",
            crate::config::CacheMode::Prefix,
            true,
        )
        .await;
        let [message] = &said[..] else {
            panic!("one warning: {said:?}");
        };
        assert!(
            message.contains("system prompt differs")
                && message.contains("invalidated in full")
                && message.contains("cache miss"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn a_resume_says_the_same_in_markers_mode_and_nothing_in_none_mode() {
        let marked =
            resume_cache_warnings("base", "other", crate::config::CacheMode::Markers, true).await;
        assert_eq!(marked.len(), 1, "{marked:?}");
        let silent =
            resume_cache_warnings("base", "other", crate::config::CacheMode::None, true).await;
        assert!(silent.is_empty(), "{silent:?}");
    }

    #[tokio::test]
    async fn a_resume_with_no_request_in_the_log_has_no_cache_to_lose() {
        let said =
            resume_cache_warnings("base", "other", crate::config::CacheMode::Prefix, false).await;
        assert!(said.is_empty(), "{said:?}");
    }

    #[test]
    fn a_new_encoder_version_is_a_cause_only_for_the_same_api() {
        let request = |api: &str, encoder_version: u32| servo_agent_sdk::Event {
            seq: Some(1),
            ts: None,
            payload: servo_agent_sdk::EventPayload::ModelRequest {
                turn_id: servo_agent_sdk::TurnId::from("turn_1"),
                req_id: servo_agent_sdk::ReqId::from("req_1"),
                attempt: 1,
                provider: "test".to_owned(),
                api: api.to_owned(),
                encoder_version,
                model: "m".to_owned(),
                reasoning_effort: None,
                cache_markers: false,
                message_ids: Vec::new(),
                messages_blob: None,
                tools_blob: None,
                params: serde_json::Map::new(),
                system_prompt_sha256: crate::hash::sha256_hex(b"p"),
                body_sha256: crate::hash::sha256_hex(b"b"),
                body_len: 1,
                dialect: Default::default(),
            },
        };
        let prompt = crate::hash::sha256_hex(b"p");
        let causes = |events: &[servo_agent_sdk::Event], api: &str, version: Option<u32>| {
            super::resume_cache_causes(events, None, &prompt, api, version)
        };
        let log = [request("chat_completions", 3)];
        let moved = causes(&log, "chat_completions", Some(4));
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(
            moved[0].contains("version 4") && moved[0].contains("not the 3"),
            "{moved:?}"
        );
        assert!(causes(&log, "chat_completions", Some(3)).is_empty());
        assert!(
            causes(&log, "chat_completions", None).is_empty(),
            "an unresolved provider has no encoder version to compare yet"
        );
        assert!(
            causes(&log, "messages", Some(9)).is_empty(),
            "another dialect has no version to compare"
        );
        assert!(causes(&[], "chat_completions", Some(4)).is_empty());
        assert_eq!(super::cache_reset_note(&[]), None);
    }

    /// The warnings a reload from `(old, old_mode)` to `(new, new_mode)` reports.
    async fn reload_cache_warnings(
        old: &str,
        old_mode: crate::config::CacheMode,
        new: &str,
        new_mode: crate::config::CacheMode,
    ) -> Vec<String> {
        let cwd = tempfile::tempdir().expect("temp dir");
        let mut set = settings(cwd.path());
        set.reasoning.caching = old_mode;
        let mut session = Session::start(
            set,
            reload_prompt(old),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(DiscardEvents)),
        );
        let path = cwd.path().to_path_buf();
        let new = new.to_owned();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&path, reload_prompt(&new));
            fresh.reasoning.caching = new_mode;
            Ok(fresh)
        })));
        session
            .reload()
            .await
            .expect("the reload succeeds")
            .warnings
    }

    #[tokio::test]
    async fn a_reload_that_changes_the_prompt_says_the_cache_is_invalidated_in_full() {
        use crate::config::CacheMode::Prefix;
        let warnings = reload_cache_warnings("before", Prefix, "after", Prefix).await;
        let [note] = &warnings[..] else {
            panic!("one warning: {warnings:?}");
        };
        assert!(
            note.starts_with("the system prompt changed, so")
                && note.contains("invalidated in full"),
            "{note}"
        );
    }

    #[tokio::test]
    async fn a_reload_that_renders_the_same_prompt_leaves_the_cache_alone() {
        use crate::config::CacheMode::Prefix;
        let warnings = reload_cache_warnings("same", Prefix, "same", Prefix).await;
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[tokio::test]
    async fn turning_markers_on_or_off_rewrites_every_message_and_the_reload_says_so() {
        use crate::config::CacheMode::{Markers, None, Prefix};
        let on = reload_cache_warnings("same", Prefix, "same", Markers).await;
        assert!(
            on.len() == 1 && on[0].starts_with("the cache markers were turned on or off"),
            "{on:?}"
        );
        let off = reload_cache_warnings("same", Markers, "same", None).await;
        assert_eq!(
            off.len(),
            0,
            "the new mode is none, so nothing is said: {off:?}"
        );
        let off_loud = reload_cache_warnings("same", Markers, "same", Prefix).await;
        assert_eq!(off_loud.len(), 1, "{off_loud:?}");
        let both = reload_cache_warnings("a", Prefix, "b", Markers).await;
        assert!(
            both.len() == 1
                && both[0].starts_with("the system prompt changed and the cache markers"),
            "{both:?}"
        );
        let between_quiet_modes = reload_cache_warnings("same", Prefix, "same", None).await;
        assert!(between_quiet_modes.is_empty(), "{between_quiet_modes:?}");
    }

    #[tokio::test]
    async fn a_reload_to_none_says_nothing_even_when_the_prompt_changed() {
        use crate::config::CacheMode::{None, Prefix};
        let warnings = reload_cache_warnings("before", Prefix, "after", None).await;
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    /// A session in a log line names the conversation and what answers it, which is
    /// what a person reading a crash needs, and its counter begins at one when
    /// nothing has started it.
    #[test]
    fn a_session_names_its_conversation_when_debugged() {
        let cwd = std::env::temp_dir();
        let session = session(&cwd);
        let shown = format!("{session:?}");
        assert!(shown.contains("sess_1"), "{shown}");
        assert!(shown.contains("test"), "{shown}");
        assert_eq!(session.id().as_str(), "sess_1");
        assert!(
            !session.prompt().text().is_empty(),
            "the session carries the prompt it was started with"
        );
        assert_eq!(
            super::Ids::default().next("turn"),
            "turn_1",
            "a counter with no start begins where the first id is"
        );
    }
    struct TestRedactor;

    impl servo_agent_sdk::Redactor for TestRedactor {
        fn id(&self) -> &str {
            "session-test-redactor"
        }

        fn redact(&self, text: &str, known: &[String]) -> servo_agent_sdk::Redaction {
            let mut output = text.to_owned();
            let mut count = 0;
            for needle in known.iter().map(String::as_str).chain(["session-secret"]) {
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

    struct StreamingTestRedactor;

    impl servo_agent_sdk::Redactor for StreamingTestRedactor {
        fn id(&self) -> &str {
            "session-streaming-test-redactor"
        }

        fn redact(&self, text: &str, _known: &[String]) -> servo_agent_sdk::Redaction {
            let hits = text.matches("session-secret").count();
            servo_agent_sdk::Redaction {
                text: text.replace("session-secret", "[redacted]"),
                count: hits,
            }
        }

        fn redact_stream(&self, text: &str, _known: &[String]) -> servo_agent_sdk::StreamRedaction {
            let marker = "session-secret";
            let mut cut = text.len();
            for k in (1..marker.len()).rev() {
                if text.ends_with(&marker[..k]) {
                    cut = text.len() - k;
                    break;
                }
            }
            while cut > 0 && !text.is_char_boundary(cut) {
                cut -= 1;
            }
            servo_agent_sdk::StreamRedaction {
                text: text[..cut].replace(marker, "[redacted]"),
                consumed: cut,
            }
        }
    }

    fn streaming_test_redaction() -> crate::plugins::RedactionBoundary {
        crate::plugins::RedactionBoundary::new(Some(Arc::new(StreamingTestRedactor)), None)
    }

    fn test_redaction() -> crate::plugins::RedactionBoundary {
        crate::plugins::RedactionBoundary::new(Some(Arc::new(TestRedactor)), None)
    }

    #[derive(Debug, Default)]
    struct Captures(Mutex<std::collections::BTreeMap<String, Vec<u8>>>);

    impl Captures {
        fn bytes(&self, blob: &servo_agent_sdk::BlobRef) -> Vec<u8> {
            let hex = blob
                .as_str()
                .strip_prefix("sha256:")
                .expect("a sha256 blob reference");
            self.0
                .lock()
                .expect("no test poisons the lock")
                .get(hex)
                .cloned()
                .expect("the blob was captured")
        }
    }

    impl Captures {
        /// Put `bytes` in the store the way a session that stored them earlier did.
        fn write_for_test(&self, bytes: &[u8]) -> super::Result<servo_agent_sdk::BlobRef> {
            super::BlobStore::write(self, bytes)
        }
    }

    impl super::BlobStore for Captures {
        fn write(&self, bytes: &[u8]) -> super::Result<servo_agent_sdk::BlobRef> {
            let hash = crate::hash::sha256_hex(bytes);
            let hex = hash.as_str().to_owned();
            self.0
                .lock()
                .expect("no test poisons the lock")
                .insert(hex.clone(), bytes.to_vec());
            Ok(servo_agent_sdk::BlobRef::new(format!("sha256:{hex}")))
        }

        fn read(&self, blob: &servo_agent_sdk::BlobRef) -> super::Result<Vec<u8>> {
            let hex = blob.as_str().strip_prefix("sha256:").unwrap_or_default();
            self.0
                .lock()
                .expect("no test poisons the lock")
                .get(hex)
                .cloned()
                .ok_or_else(|| super::Error::Other(format!("no blob {blob}")))
        }
    }

    /// A cancelled command skips `ToolAfter`, but the output still reaches the
    /// log and the transcript: the host's redaction runs after the hooks and
    /// before either record is built, so an interrupt cannot smuggle a secret in.
    #[tokio::test]
    async fn an_interrupted_command_is_redacted_before_the_log_keeps_it() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        let hooks = vec![pointed(
            "canceller",
            servo_agent_sdk::HookPoint::ToolBefore,
            move |_: &mut servo_agent_sdk::HookEvent<'_>| {
                let trigger = trigger.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    trigger.cancel();
                });
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        )];
        let provider = Plays::new([
            running("printf 'session-secret\\n'; sleep 5"),
            saying("done", FinishReason::STOP),
        ]);
        let mut session = session_watched(&cwd, &keeps, provider, hooks);
        session.set_redaction(test_redaction());
        let turn = session
            .send("run it", &cancel)
            .await
            .expect("an interrupted turn is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Interrupted);
        let results = committed_of(&keeps, on_result);
        let [
            servo_agent_sdk::EventPayload::ToolFinished {
                output_inline,
                interrupted,
                ..
            },
        ] = &results[..]
        else {
            panic!("one result: {results:?}");
        };
        assert!(interrupted, "the command was stopped by the turn");
        assert!(
            output_inline.contains("[redacted]"),
            "the host redaction ran even though ToolAfter was skipped: {output_inline}"
        );
        assert!(!output_inline.contains("session-secret"), "{output_inline}");
        let transcript = serde_json::to_string(
            &session
                .transcript
                .iter()
                .map(|(_, message)| message.clone())
                .collect::<Vec<_>>(),
        )
        .expect("the transcript serializes");
        assert!(!transcript.contains("session-secret"), "{transcript}");
    }

    /// Who served a reply and why it ended are the endpoint's strings as much as
    /// the text is, so they cross the same boundary: in the record, in the parsed
    /// reply blob, which has to agree with it, and in the warnings made from them.
    #[tokio::test]
    async fn the_served_names_and_the_ending_are_redacted_like_the_rest_of_a_reply() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let mut config = settings(&cwd);
        config.blobs = Some(captures.clone() as Arc<dyn super::BlobStore>);
        let reply = |fingerprint: &str| {
            vec![
                Ok(ModelDelta::Text {
                    text: "ok".to_owned(),
                }),
                Ok(ModelDelta::Served(servo_agent_sdk::ServedBy {
                    model: Some("session-secret-model".to_owned()),
                    system_fingerprint: Some(fingerprint.to_owned()),
                    service_tier: Some("session-secret-tier".to_owned()),
                })),
                finishing("session-secret-ending"),
            ]
        };
        let provider = Plays::new([reply("fp_a"), reply("session-secret-fp")]);
        let mut session = session_with_settings(&cwd, &keeps, config, provider);
        session.set_redaction(test_redaction());

        for input in ["first", "second"] {
            session
                .send(input, &CancellationToken::new())
                .await
                .expect("the turn runs");
        }

        let logged = committed(&keeps)
            .iter()
            .map(|event| serde_json::to_string(event).expect("an event serializes"))
            .collect::<String>();
        assert!(!logged.contains("session-secret"), "{logged}");
        let replies = committed_of(&keeps, on_reply);
        let servo_agent_sdk::EventPayload::ModelResponse {
            served: Some(served),
            finish_reason,
            raw_blob,
            ..
        } = &replies[0]
        else {
            panic!("a reply that says who served it: {replies:?}");
        };
        assert_eq!(served.model.as_deref(), Some("[redacted]-model"));
        assert_eq!(served.service_tier.as_deref(), Some("[redacted]-tier"));
        assert_eq!(finish_reason.as_str(), "[redacted]-ending");
        let parsed: crate::response::ParsedReply =
            serde_json::from_slice(&captures.bytes(raw_blob)).expect("a parsed reply");
        assert_eq!(parsed.finish_reason.as_ref(), Some(finish_reason));
        let warnings = warnings_in(&keeps);
        for code in ["served_model", "finish_reason", "prompt_cache"] {
            assert!(
                messages_of(&warnings, code)
                    .iter()
                    .any(|message| message.contains("[redacted]")),
                "{code}: {warnings:?}"
            );
        }
    }

    /// A thought that arrived as `reasoning` is marked in the record, the
    /// transcript, and the parsed blob, so neither this session nor a resumed one
    /// sends it back unasked. One fragment of `reasoning_content` makes the reply
    /// a `reasoning_content` reply.
    #[tokio::test]
    async fn a_reply_is_marked_only_when_all_its_thought_arrived_as_reasoning() {
        use servo_agent_sdk::ReasoningField::Reasoning;
        for (fragments, marked) in [
            (vec![("a", Some(Reasoning)), ("b", Some(Reasoning))], true),
            (vec![("a", None), ("b", None)], false),
            (vec![("a", Some(Reasoning)), ("b", None)], false),
            (vec![("a", None), ("b", Some(Reasoning))], false),
            // A fragment with no text, only structured entries, says nothing
            // about where the text came from.
            (vec![("", None), ("b", Some(Reasoning))], true),
            (vec![("a", Some(Reasoning)), ("", None)], true),
        ] {
            let cwd = std::env::temp_dir();
            let keeps = Keeps::default();
            let captures = Arc::new(Captures::default());
            let mut config = settings(&cwd);
            config.blobs = Some(captures.clone() as Arc<dyn super::BlobStore>);
            let mut reply: Vec<super::Result<ModelDelta>> = fragments
                .iter()
                .map(|(text, field)| {
                    Ok(ModelDelta::Reasoning {
                        text: (*text).to_owned(),
                        details: None,
                        field: *field,
                    })
                })
                .collect();
            reply.extend(saying("done", FinishReason::STOP));
            let mut session = session_with_settings(&cwd, &keeps, config, Plays::new([reply]));

            session
                .send("think", &CancellationToken::new())
                .await
                .expect("the turn runs");

            let expected = marked.then_some(Reasoning);
            let replies = committed_of(&keeps, on_reply);
            let servo_agent_sdk::EventPayload::ModelResponse {
                reasoning_field,
                raw_blob,
                ..
            } = &replies[0]
            else {
                panic!("a reply: {replies:?}");
            };
            assert_eq!(*reasoning_field, expected, "{fragments:?}");
            let parsed: crate::response::ParsedReply =
                serde_json::from_slice(&captures.bytes(raw_blob)).expect("a parsed reply");
            assert_eq!(parsed.reasoning_field, expected, "{fragments:?}");
            assert!(
                matches!(
                    session.messages().last(),
                    Some(Message::Assistant { reasoning_field, .. }) if *reasoning_field == expected
                ),
                "{fragments:?}: {:?}",
                session.messages()
            );
        }
    }

    /// The reply is persisted in its parsed blob and announced before the
    /// `model.response` hook sees it, and a final reply never reaches a request
    /// hook: the host redacts the reply before writing either record, so the
    /// blob, event, transcript, replay request, and streamed deltas all agree.
    #[tokio::test]
    async fn a_reply_is_redacted_before_it_is_stored_or_delivered() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let mut config = settings(&cwd);
        config.blobs = Some(captures.clone() as Arc<dyn super::BlobStore>);
        let provider = Plays::new([
            vec![
                Ok(ModelDelta::Reasoning {
                    text: "session-secret thought".to_owned(),
                    details: None,
                    field: None,
                }),
                Ok(ModelDelta::Text {
                    text: "session-secret answer".to_owned(),
                }),
                Ok(ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from("call_1")),
                    name: Some("bash".to_owned()),
                    arguments: Some(
                        serde_json::json!({
                            "command": "printf 'ok'",
                            "description": "session-secret description",
                        })
                        .to_string(),
                    ),
                }),
                finishing(FinishReason::TOOL_CALLS),
            ],
            saying("done", FinishReason::STOP),
        ]);
        let mut session = Session::start(
            config,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            provider.clone(),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );
        session.set_redaction(test_redaction());
        let turn = session
            .send("please repeat session-secret", &CancellationToken::new())
            .await
            .expect("the turn runs");
        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);

        let all_events = keeps
            .events()
            .iter()
            .map(|event| serde_json::to_string(event).expect("an event serializes"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!all_events.contains("session-secret"), "{all_events}");
        assert!(all_events.contains("[redacted] answer"), "{all_events}");
        assert!(all_events.contains("[redacted] thought"), "{all_events}");
        assert!(
            all_events.contains("[redacted] description"),
            "{all_events}"
        );
        let replies = committed_of(&keeps, on_reply);
        let servo_agent_sdk::EventPayload::ModelResponse {
            text,
            reasoning,
            tool_calls,
            raw_blob,
            ..
        } = &replies[0]
        else {
            panic!("one reply: {replies:?}");
        };
        assert_eq!(text, "[redacted] answer");
        assert_eq!(reasoning.as_deref(), Some("[redacted] thought"));
        assert_eq!(
            tool_calls[0].arguments_raw,
            r#"{"command":"printf 'ok'","description":"[redacted] description"}"#
        );
        let stored = String::from_utf8(captures.bytes(raw_blob)).expect("the reply blob is UTF-8");
        assert!(!stored.contains("session-secret"), "{stored}");
        assert!(stored.contains("[redacted] answer"), "{stored}");
        assert!(stored.contains("[redacted] thought"), "{stored}");
        let asked = provider.asked();
        let second = serde_json::to_string(&asked[1]).expect("the request serializes");
        assert!(!second.contains("session-secret"), "{second}");
        assert!(second.contains("[redacted] answer"), "{second}");
        assert!(second.contains("[redacted] thought"), "{second}");
    }

    /// A session started with raw prompt text still sends and stores only the
    /// redacted prompt: the request cites the hash of the bytes it wrote, so a
    /// replay resolves the same text even without a `ModelRequest` hook.
    #[tokio::test]
    async fn a_host_redacted_prompt_is_stored_and_hashed_with_the_request() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let mut config = settings(&cwd);
        config.blobs = Some(captures.clone() as Arc<dyn super::BlobStore>);
        let prompt = crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
            &servo_agent_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .with_text("base prompt session-secret");
        let provider = Plays::new([saying("done", FinishReason::STOP)]);
        let mut session = Session::start(
            config,
            prompt,
            provider.clone(),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );
        session.set_redaction(test_redaction());
        session
            .send("go", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(provider.asked()[0].system_prompt, "base prompt [redacted]");
        let requests = committed_of(&keeps, on_request);
        let servo_agent_sdk::EventPayload::ModelRequest {
            system_prompt_sha256,
            ..
        } = &requests[0]
        else {
            panic!("one request: {requests:?}");
        };
        let expected = crate::hash::sha256_hex(b"base prompt [redacted]");
        assert_eq!(system_prompt_sha256, &expected);
        let stored = String::from_utf8(captures.bytes(&servo_agent_sdk::BlobRef::new(format!(
            "sha256:{system_prompt_sha256}"
        ))))
        .expect("the prompt blob is UTF-8");
        assert_eq!(stored, "base prompt [redacted]");
    }

    #[tokio::test]
    async fn a_secret_split_across_reply_deltas_is_redacted_before_it_is_streamed() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([vec![
            Ok(ModelDelta::Text {
                text: "session-".to_owned(),
            }),
            Ok(ModelDelta::Text {
                text: "secret answer".to_owned(),
            }),
            finishing(FinishReason::STOP),
        ]]);
        let mut session = session_with(&cwd, &keeps, provider);
        session.set_redaction(test_redaction());
        session
            .send("answer", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let streamed: Vec<String> = keeps
            .events()
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::ModelDelta {
                    text: Some(text), ..
                } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(streamed, vec!["[redacted] answer".to_owned()]);
        let replies = committed_of(&keeps, on_reply);
        let servo_agent_sdk::EventPayload::ModelResponse { text, .. } = &replies[0] else {
            panic!("one reply: {replies:?}");
        };
        assert_eq!(text, "[redacted] answer");
        let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
        assert!(!all_events.contains("session-secret"), "{all_events}");
    }

    #[tokio::test]
    async fn a_redactor_that_streams_emits_safe_deltas_before_the_reply_ends() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let (release, released) = tokio::sync::oneshot::channel();
        let provider = Gated::new(
            released,
            vec![vec![
                Ok(ModelDelta::Text {
                    text: "Hello there ".to_owned(),
                }),
                Ok(ModelDelta::Text {
                    text: "session-secret answer".to_owned(),
                }),
                finishing(FinishReason::STOP),
            ]],
        );
        let mut session = session_with(&cwd, &keeps, provider);
        session.set_redaction(streaming_test_redaction());
        let cancel = CancellationToken::new();
        let send = session.send("answer", &cancel);
        let unblock = async {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let live = keeps.events().iter().any(|event| {
                    matches!(
                        &event.payload,
                        servo_agent_sdk::EventPayload::ModelDelta {
                            text: Some(text),
                            ..
                        } if text == "Hello there "
                    )
                });
                if live {
                    release.send(()).expect("the provider is still listening");
                    break;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the redacted first delta did not stream before the reply was allowed to end"
                );
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        let (turn, ()) = tokio::join!(send, unblock);
        turn.expect("the turn runs");

        let streamed: Vec<String> = keeps
            .events()
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::ModelDelta {
                    text: Some(text), ..
                } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(
            streamed,
            vec!["Hello there ".to_owned(), "[redacted] answer".to_owned()]
        );
        let replies = committed_of(&keeps, on_reply);
        let servo_agent_sdk::EventPayload::ModelResponse { text, .. } = &replies[0] else {
            panic!("one reply: {replies:?}");
        };
        assert_eq!(text, "Hello there [redacted] answer");
        let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
        assert!(!all_events.contains("session-secret"), "{all_events}");
    }

    #[tokio::test]
    async fn a_redacted_tool_call_name_streams_before_its_arguments_and_stream_ends() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let (release, released) = tokio::sync::oneshot::channel();
        let provider = Gated::new(
            released,
            vec![
                vec![
                    Ok(ModelDelta::ToolCall {
                        index: 0,
                        id: Some(CallId::from("call_1")),
                        name: Some("bash".to_owned()),
                        arguments: Some("{\"description\":\"session-".to_owned()),
                    }),
                    Ok(ModelDelta::ToolCall {
                        index: 0,
                        id: None,
                        name: None,
                        arguments: Some("secret\",\"command\":\"true\"}".to_owned()),
                    }),
                    finishing(FinishReason::TOOL_CALLS),
                ],
                saying("done", FinishReason::STOP),
            ],
        );
        let mut session = session_with(&cwd, &keeps, provider);
        session.set_redaction(test_redaction());
        let cancel = CancellationToken::new();
        let send = session.send("answer", &cancel);
        let unblock = async {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let live = keeps.events().iter().any(|event| {
                    matches!(
                        &event.payload,
                        servo_agent_sdk::EventPayload::ModelDelta {
                            tool_call_delta: Some(delta),
                            ..
                        } if delta.name.as_deref() == Some("bash") && delta.arguments.is_none()
                    )
                });
                if live {
                    release.send(()).expect("the provider is still listening");
                    break;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the redacted tool-call name did not stream before the stream was allowed to end"
                );
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        let (turn, ()) = tokio::join!(send, unblock);
        turn.expect("the turn runs");

        let deltas: Vec<servo_agent_sdk::ToolCallDelta> = keeps
            .events()
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::ModelDelta {
                    tool_call_delta: Some(delta),
                    ..
                } => Some(delta),
                _ => None,
            })
            .collect();
        assert_eq!(
            deltas.len(),
            2,
            "metadata once, then the full call: {deltas:?}"
        );
        assert_eq!(deltas[0].name.as_deref(), Some("bash"));
        assert!(deltas[0].arguments.is_none());
        assert_eq!(deltas[1].name.as_deref(), Some("bash"));
        let arguments = deltas[1].arguments.as_deref().expect("full arguments");
        assert!(arguments.contains("[redacted]"), "{arguments}");
        assert!(!arguments.contains("session-secret"), "{arguments}");
        let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
        assert!(!all_events.contains("session-secret"), "{all_events}");
    }

    #[tokio::test]
    async fn a_legacy_cumulative_tool_name_does_not_stream_before_whole_field_redaction() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            vec![
                Ok(ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from("call_1")),
                    name: Some("https://alice:sess".to_owned()),
                    arguments: Some("{}".to_owned()),
                }),
                Ok(ModelDelta::ToolCall {
                    index: 0,
                    id: None,
                    name: Some("https://alice:session-secret@host".to_owned()),
                    arguments: None,
                }),
                finishing(FinishReason::TOOL_CALLS),
            ],
            saying("done", FinishReason::STOP),
        ]);
        let mut session = session_with(&cwd, &keeps, provider);
        session.set_redaction(streaming_test_redaction());
        session
            .send("run", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let deltas: Vec<servo_agent_sdk::ToolCallDelta> = keeps
            .events()
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::ModelDelta {
                    tool_call_delta: Some(delta),
                    ..
                } => Some(delta),
                _ => None,
            })
            .collect();
        assert_eq!(
            deltas.len(),
            1,
            "only the whole-field redacted call: {deltas:?}"
        );
        assert_eq!(
            deltas[0].name.as_deref(),
            Some("https://alice:[redacted]@host")
        );
        let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
        assert!(!all_events.contains("session-secret"), "{all_events}");
    }

    #[tokio::test]
    async fn held_reasoning_tail_flushes_before_answer_text() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([vec![
            Ok(ModelDelta::Reasoning {
                text: "thinking session-".to_owned(),
                details: None,
                field: None,
            }),
            Ok(ModelDelta::Text {
                text: "answer".to_owned(),
            }),
            finishing(FinishReason::STOP),
        ]]);
        let mut session = session_with(&cwd, &keeps, provider);
        session.set_redaction(streaming_test_redaction());
        session
            .send("answer", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let deltas: Vec<(Option<String>, Option<String>)> = keeps
            .events()
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::ModelDelta {
                    reasoning, text, ..
                } if reasoning.is_some() || text.is_some() => Some((reasoning, text)),
                _ => None,
            })
            .collect();
        assert_eq!(
            deltas,
            vec![
                (Some("thinking ".to_owned()), None),
                (Some("session-".to_owned()), None),
                (None, Some("answer".to_owned())),
            ]
        );
        let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
        assert!(!all_events.contains("session-secret"), "{all_events}");
    }

    #[tokio::test]
    async fn held_text_flushes_before_tool_metadata() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            vec![
                Ok(ModelDelta::Text {
                    text: "Answer session-".to_owned(),
                }),
                Ok(ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from("call_1")),
                    name: Some("bash".to_owned()),
                    arguments: Some("{\"command\":\"true\"}".to_owned()),
                }),
                finishing(FinishReason::TOOL_CALLS),
            ],
            saying("done", FinishReason::STOP),
        ]);
        let mut session = session_with(&cwd, &keeps, provider);
        session.set_redaction(streaming_test_redaction());
        session
            .send("run", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let mut text = String::new();
        let mut tool_seen = false;
        for event in keeps.events() {
            match event.payload {
                servo_agent_sdk::EventPayload::ModelDelta {
                    text: Some(chunk), ..
                } => {
                    if !tool_seen {
                        text.push_str(&chunk);
                    }
                }
                servo_agent_sdk::EventPayload::ModelDelta {
                    tool_call_delta: Some(delta),
                    ..
                } => {
                    assert_eq!(
                        text, "Answer session-",
                        "tool metadata arrived before held answer text: {delta:?}"
                    );
                    tool_seen = true;
                }
                _ => {}
            }
        }
        assert_eq!(text, "Answer session-");
        assert!(tool_seen);
        let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
        assert!(!all_events.contains("session-secret"), "{all_events}");
    }

    #[tokio::test]
    async fn a_redacted_status_error_keeps_its_status_and_kind() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([vec![Err(super::Error::Status {
            status: 400,
            message: "rejected session-secret".to_owned(),
            retry_after_ms: Some(250),
            api_error: None,
        })]]);
        let mut session = session_with(&cwd, &keeps, provider);
        session.set_redaction(test_redaction());
        let error = session
            .send("hello", &CancellationToken::new())
            .await
            .expect_err("the endpoint rejected the request");

        match &error {
            super::Error::Status {
                status,
                message,
                retry_after_ms,
                ..
            } => {
                assert_eq!(*status, 400);
                assert_eq!(*retry_after_ms, Some(250));
                assert_eq!(message, "rejected [redacted]");
            }
            other => panic!("expected a status error: {other:?}"),
        }
        let errors = committed_of(&keeps, on_error);
        let [
            servo_agent_sdk::EventPayload::ModelError {
                error_kind,
                status,
                message,
                ..
            },
        ] = &errors[..]
        else {
            panic!("one model error: {errors:?}");
        };
        assert_eq!(error_kind.as_str(), "http_status");
        assert_eq!(*status, Some(400));
        assert_eq!(message, "HTTP 400: rejected [redacted]");
    }

    #[test]
    fn an_audio_part_is_an_attachment_of_its_own_kind() {
        let audio = servo_agent_sdk::ContentPart::Audio {
            media_type: "audio/wav".to_owned(),
            blob: servo_agent_sdk::BlobRef::new("sha256:aud"),
            name: "memo.wav".to_owned(),
        };
        let (kind, blob) = super::attachment_of(&audio).expect("audio is an attachment");
        assert_eq!(kind, crate::config::Part::Audio);
        assert_eq!(blob.as_str(), "sha256:aud");
        assert_eq!(
            super::omitted_note(&audio, "gpt-5"),
            "[audio memo.wav omitted: model gpt-5 does not accept audio files]"
        );
        let text = servo_agent_sdk::ContentPart::Text {
            text: "hi".to_owned(),
        };
        assert!(super::attachment_of(&text).is_none());
    }

    // --- files attached to a message ---

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    const PDF: &[u8] = b"%PDF-1.7\n%%EOF\n";
    const WAV: &[u8] = b"RIFF\x24\0\0\0WAVEfmt ";

    fn blob_of(bytes: &[u8]) -> servo_agent_sdk::BlobRef {
        servo_agent_sdk::BlobRef::new(format!("sha256:{}", crate::hash::sha256_hex(bytes)))
    }

    /// A session over a blob store the test can read back, on a model the config
    /// declares to take `parts` (undeclared when `None`).
    fn attaching(
        cwd: &Path,
        keeps: &Keeps,
        captures: &Arc<Captures>,
        provider: Arc<Plays>,
        parts: Option<&[super::Part]>,
    ) -> Session {
        let mut config = settings(cwd);
        config.blobs = Some(captures.clone() as Arc<dyn super::BlobStore>);
        config.reasoning.parts = parts.map(|declared| declared.iter().copied().collect());
        session_with_settings(cwd, keeps, config, provider)
    }

    fn png_part() -> servo_agent_sdk::ContentPart {
        servo_agent_sdk::ContentPart::Image {
            media_type: "image/png".to_owned(),
            blob: blob_of(PNG),
            name: Some("shot.png".to_owned()),
        }
    }

    fn text_part(text: &str) -> servo_agent_sdk::ContentPart {
        servo_agent_sdk::ContentPart::Text {
            text: text.to_owned(),
        }
    }

    fn sent_user_messages(keeps: &Keeps) -> Vec<Vec<servo_agent_sdk::ContentPart>> {
        committed_of(keeps, |payload| {
            matches!(payload, servo_agent_sdk::EventPayload::UserMessage { .. })
        })
        .into_iter()
        .filter_map(|payload| match payload {
            servo_agent_sdk::EventPayload::UserMessage { content, .. } => Some(content),
            _ => None,
        })
        .collect()
    }

    fn attachment_warnings(keeps: &Keeps) -> Vec<String> {
        committed_of(keeps, on_warning)
            .into_iter()
            .filter_map(|payload| match payload {
                servo_agent_sdk::EventPayload::Warning { code, message }
                    if code == "attachments" =>
                {
                    Some(message)
                }
                _ => None,
            })
            .collect()
    }

    /// The store a session writes an attachment to is the one it reads it back
    /// from, by the reference the write returned.
    #[test]
    fn an_open_session_reads_back_the_blob_it_wrote() {
        use super::BlobStore as _;
        let home = tempfile::tempdir().expect("temp dir");
        let store = crate::store::SessionStore::at(home.path().join("sessions"));
        let open = store
            .create(crate::store::NewSession {
                cwd: "/work".to_owned(),
                model: "test".to_owned(),
                provider: "test".to_owned(),
                api: "chat_completions".to_owned(),
                servo_version: "0.0.0".to_owned(),
            })
            .expect("create");

        let blob = open.write(PNG).expect("the blob is written");
        assert_eq!(blob, blob_of(PNG));
        assert_eq!(open.read(&blob).expect("the blob is read"), PNG);
        let missing = servo_agent_sdk::BlobRef::new(format!("sha256:{}", "0".repeat(64)));
        assert!(open.read(&missing).is_err());
        let invalid = servo_agent_sdk::BlobRef::new("sha256:../elsewhere");
        assert!(open.read(&invalid).is_err());
    }

    #[tokio::test]
    async fn a_file_attached_to_a_message_is_stored_recorded_and_sent() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([saying("a picture", FinishReason::STOP)]);
        let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);

        session
            .send_with(
                "what is this?",
                vec![crate::Attachment::new("shot.png", PNG.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect("the turn runs");

        assert_eq!(
            sent_user_messages(&keeps),
            vec![vec![png_part(), text_part("what is this?")]],
            "the file goes first, then the words"
        );
        assert_eq!(captures.bytes(&blob_of(PNG)), PNG);
        let asked = provider.asked();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].media.get(&blob_of(PNG)), Some(PNG));
        assert_eq!(
            asked[0].messages[0],
            Message::User {
                content: vec![png_part(), text_part("what is this?")],
                name: None
            }
        );
    }

    #[tokio::test]
    async fn a_pdf_is_recorded_as_a_document_with_its_name() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([saying("read it", FinishReason::STOP)]);
        let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);

        session
            .send_with(
                "summarize",
                vec![crate::Attachment::new("spec.pdf", PDF.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect("the turn runs");

        assert_eq!(
            sent_user_messages(&keeps),
            vec![vec![
                servo_agent_sdk::ContentPart::Document {
                    media_type: "application/pdf".to_owned(),
                    blob: blob_of(PDF),
                    name: "spec.pdf".to_owned(),
                },
                text_part("summarize"),
            ]]
        );
        assert_eq!(provider.asked()[0].media.get(&blob_of(PDF)), Some(PDF));
    }

    #[tokio::test]
    async fn a_wav_is_recorded_as_audio_and_its_bytes_ride_the_request() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([saying("heard it", FinishReason::STOP)]);
        let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);

        session
            .send_with(
                "transcribe",
                vec![crate::Attachment::new("memo.wav", WAV.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect("the turn runs");

        assert_eq!(
            sent_user_messages(&keeps),
            vec![vec![
                servo_agent_sdk::ContentPart::Audio {
                    media_type: "audio/wav".to_owned(),
                    blob: blob_of(WAV),
                    name: "memo.wav".to_owned(),
                },
                text_part("transcribe"),
            ]]
        );
        assert_eq!(provider.asked()[0].media.get(&blob_of(WAV)), Some(WAV));
    }

    /// A model declared to take text only gets the refusal and hint images and
    /// PDFs get; one that declares audio takes the file.
    #[tokio::test]
    async fn audio_is_refused_for_a_model_that_does_not_declare_it() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([saying("unreached", FinishReason::STOP)]);
        let mut session = attaching(
            &cwd,
            &keeps,
            &captures,
            provider.clone(),
            Some(&[super::Part::Text]),
        );

        let error = session
            .send_with(
                "transcribe",
                vec![crate::Attachment::new("memo.wav", WAV.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect_err("the model does not take audio");

        assert!(
            matches!(
                &error,
                super::Error::Invalid(message)
                    if message.contains("declared not to accept audio")
                        && message.contains("capabilities.parts")
            ),
            "{error:?}"
        );
        assert!(committed(&keeps).is_empty());
        assert!(provider.asked().is_empty());

        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut session = attaching(
            &cwd,
            &Keeps::default(),
            &captures,
            provider,
            Some(&[super::Part::Audio]),
        );
        session
            .send_with(
                "transcribe",
                vec![crate::Attachment::new("memo.wav", WAV.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect("audio is declared");
    }

    /// A message is refused whole: no file of it is kept, nothing is recorded, and
    /// the model is never asked.
    #[tokio::test]
    async fn a_message_with_an_unusable_file_is_refused_before_anything_is_recorded() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([saying("unreached", FinishReason::STOP)]);
        let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);

        let error = session
            .send_with(
                "look",
                vec![
                    crate::Attachment::new("shot.png", PNG.to_vec()),
                    crate::Attachment::new("notes.txt", b"just words".to_vec()),
                ],
                &CancellationToken::new(),
            )
            .await
            .expect_err("a text file is not an attachment");

        assert!(
            matches!(&error, super::Error::Invalid(message) if message.contains("notes.txt")),
            "{error:?}"
        );
        assert!(committed(&keeps).is_empty(), "nothing is recorded");
        assert!(
            captures
                .0
                .lock()
                .expect("no test poisons the lock")
                .is_empty(),
            "the valid file was not kept either"
        );
        assert!(provider.asked().is_empty());
    }

    #[tokio::test]
    async fn a_kind_the_model_is_declared_not_to_take_refuses_the_message() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([saying("unreached", FinishReason::STOP)]);
        let mut session = attaching(
            &cwd,
            &keeps,
            &captures,
            provider.clone(),
            Some(&[super::Part::Image]),
        );

        let error = session
            .send_with(
                "read",
                vec![crate::Attachment::new("spec.pdf", PDF.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect_err("the model does not take a pdf");

        assert!(
            matches!(
                &error,
                super::Error::Invalid(message)
                    if message.contains("declared not to accept pdf")
                        && message.contains("capabilities.parts")
            ),
            "{error:?}"
        );
        assert!(committed(&keeps).is_empty());
        assert!(provider.asked().is_empty());

        // The kind it does take goes through.
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut session = attaching(
            &cwd,
            &Keeps::default(),
            &captures,
            provider,
            Some(&[super::Part::Image]),
        );
        session
            .send_with(
                "look",
                vec![crate::Attachment::new("shot.png", PNG.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect("an image is declared");
    }

    #[tokio::test]
    async fn a_session_with_no_blob_store_cannot_keep_a_file() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut session = session_with(&cwd, &keeps, Plays::new([]));

        let error = session
            .send_with(
                "look",
                vec![crate::Attachment::new("shot.png", PNG.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect_err("nowhere to keep it");

        assert!(
            matches!(&error, super::Error::Invalid(message) if message.contains("no blob store")),
            "{error:?}"
        );
        assert!(committed(&keeps).is_empty());
    }

    #[tokio::test]
    async fn a_file_the_store_cannot_take_refuses_the_message_naming_it() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut config = settings(&cwd);
        config.blobs = Some(Arc::new(FailingBlobs));
        let mut session = session_with_settings(&cwd, &keeps, config, Plays::new([]));

        let error = session
            .send_with(
                "look",
                vec![crate::Attachment::new("shot.png", PNG.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect_err("the disk is full");

        assert!(
            matches!(&error, super::Error::Other(message) if message.contains("shot.png") && message.contains("disk is full")),
            "{error:?}"
        );
        assert!(committed(&keeps).is_empty());
    }

    #[tokio::test]
    async fn a_message_with_no_file_is_recorded_exactly_as_it_was_before_files_existed() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([saying("hi", FinishReason::STOP)]);
        let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);

        session
            .send("just words", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(
            sent_user_messages(&keeps),
            vec![vec![text_part("just words")]]
        );
        assert!(provider.asked()[0].media.is_empty());
    }

    #[tokio::test]
    async fn a_file_from_an_earlier_turn_is_sent_again_with_the_next_one() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([
            saying("a picture", FinishReason::STOP),
            saying("still a picture", FinishReason::STOP),
        ]);
        let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
        let cancel = CancellationToken::new();
        session
            .send_with(
                "what is this?",
                vec![crate::Attachment::new("shot.png", PNG.to_vec())],
                &cancel,
            )
            .await
            .expect("the first turn runs");
        session
            .send("and its colors?", &cancel)
            .await
            .expect("the second turn runs");

        let asked = provider.asked();
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[1].media.get(&blob_of(PNG)), Some(PNG));
        assert_eq!(
            asked[1].messages[0],
            Message::User {
                content: vec![png_part(), text_part("what is this?")],
                name: None
            }
        );
    }

    /// A resumed session starts with the references and none of the bytes, and
    /// reads each back from the store the first round that cites it.
    #[tokio::test]
    async fn a_resumed_session_reads_an_attachment_back_from_the_store() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        captures
            .write_for_test(PNG)
            .expect("the file is in the store");
        let provider = Plays::new([saying("still a picture", FinishReason::STOP)]);
        let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
        let earlier = MsgId::from("msg_1");
        session.transcript.push((
            earlier.clone(),
            Message::User {
                content: vec![png_part(), text_part("what is this?")],
                name: None,
            },
        ));
        session.logged.push(earlier);

        session
            .send("and its colors?", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(provider.asked()[0].media.get(&blob_of(PNG)), Some(PNG));
        assert!(
            session
                .media
                .lock()
                .expect("no test poisons the lock")
                .get(&blob_of(PNG))
                .is_some(),
            "kept, so the next round does not read it again"
        );
    }

    #[tokio::test]
    async fn an_attachment_whose_stored_copy_changed_is_not_sent() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        captures.0.lock().expect("no test poisons the lock").insert(
            crate::hash::sha256_hex(PNG).as_str().to_owned(),
            b"not the picture".to_vec(),
        );
        let provider = Plays::new([saying("unreached", FinishReason::STOP)]);
        let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
        let earlier = MsgId::from("msg_1");
        session.transcript.push((
            earlier.clone(),
            Message::User {
                content: vec![png_part(), text_part("what is this?")],
                name: None,
            },
        ));
        session.logged.push(earlier);

        let error = session
            .send("and its colors?", &CancellationToken::new())
            .await
            .expect_err("the stored bytes are not the image");

        assert!(
            error.to_string().contains("does not match its hash"),
            "{error}"
        );
        assert!(
            provider.asked().is_empty(),
            "nothing was asked of the model"
        );
    }

    #[tokio::test]
    async fn an_attachment_the_store_no_longer_holds_fails_the_round_naming_it() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([saying("unreached", FinishReason::STOP)]);
        let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
        let earlier = MsgId::from("msg_1");
        session.transcript.push((
            earlier.clone(),
            Message::User {
                content: vec![png_part(), text_part("what is this?")],
                name: None,
            },
        ));
        session.logged.push(earlier);

        let error = session
            .send("and its colors?", &CancellationToken::new())
            .await
            .expect_err("the file is gone");

        assert!(error.to_string().contains(blob_of(PNG).as_str()), "{error}");
        assert!(provider.asked().is_empty());
    }

    /// A model switched to one declared not to take images still has the picture
    /// in its history. It reads a note where the picture was, the log keeps the
    /// picture, and the person is told once however many rounds the turn takes.
    #[tokio::test]
    async fn an_attachment_a_model_cannot_take_is_left_out_with_a_note_and_one_warning() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([
            saying("a picture", FinishReason::STOP),
            running("true"),
            saying("no picture here", FinishReason::STOP),
        ]);
        let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
        let cancel = CancellationToken::new();
        session
            .send_with(
                "what is this?",
                vec![crate::Attachment::new("shot.png", PNG.to_vec())],
                &cancel,
            )
            .await
            .expect("the first turn runs");
        // `/model` moved the session to one that takes text only.
        session.settings.reasoning.parts = Some(std::collections::BTreeSet::new());

        session
            .send("and now?", &cancel)
            .await
            .expect("the second turn runs");

        let asked = provider.asked();
        assert_eq!(asked.len(), 3, "one round, then two");
        let note = "[image shot.png omitted: model test does not accept images]";
        for request in &asked[1..] {
            assert_eq!(
                request.messages[0],
                Message::User {
                    content: vec![text_part(note), text_part("what is this?")],
                    name: None
                },
                "the note stands where the picture was"
            );
        }
        // The log still holds the picture.
        assert_eq!(
            sent_user_messages(&keeps)[0],
            vec![png_part(), text_part("what is this?")]
        );
        assert_eq!(
            session.messages()[0],
            Message::User {
                content: vec![png_part(), text_part("what is this?")],
                name: None
            }
        );
        let warnings = attachment_warnings(&keeps);
        assert_eq!(warnings.len(), 1, "once for the turn: {warnings:?}");
        assert!(warnings[0].contains("image"), "{}", warnings[0]);
        assert!(warnings[0].contains("`test`"), "{}", warnings[0]);

        // What the record cites is what was sent: the note, not the picture.
        let requests = committed_of(&keeps, |payload| {
            matches!(payload, servo_agent_sdk::EventPayload::ModelRequest { .. })
        });
        let Some(servo_agent_sdk::EventPayload::ModelRequest {
            messages_blob: Some(blob),
            ..
        }) = requests.last()
        else {
            panic!("the last request cites the list it sent: {requests:?}");
        };
        let stored: Vec<Message> =
            serde_json::from_slice(&captures.bytes(blob)).expect("the list is stored");
        assert_eq!(
            stored[0],
            Message::User {
                content: vec![text_part(note), text_part("what is this?")],
                name: None
            }
        );
    }

    /// A PDF is left out the same way, by its own name for the kind.
    #[tokio::test]
    async fn a_pdf_a_model_cannot_take_is_left_out_naming_pdfs() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut session = attaching(
            &cwd,
            &keeps,
            &captures,
            provider.clone(),
            Some(&[super::Part::Image]),
        );
        let earlier = MsgId::from("msg_1");
        session.transcript.push((
            earlier.clone(),
            Message::User {
                content: vec![
                    servo_agent_sdk::ContentPart::Document {
                        media_type: "application/pdf".to_owned(),
                        blob: blob_of(PDF),
                        name: "spec.pdf".to_owned(),
                    },
                    text_part("read it"),
                ],
                name: None,
            },
        ));
        session.logged.push(earlier);

        session
            .send("and?", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(
            provider.asked()[0].messages[0],
            Message::User {
                content: vec![
                    text_part("[PDF spec.pdf omitted: model test does not accept PDFs]"),
                    text_part("read it")
                ],
                name: None
            }
        );
        assert_eq!(attachment_warnings(&keeps).len(), 1);
    }

    /// An endpoint that turns a request away, for a model nobody said refuses
    /// files, is most likely saying it cannot read this one; the person is told
    /// where to say so.
    #[tokio::test]
    async fn a_refusal_of_a_file_the_config_never_declared_points_at_the_declaration() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([vec![Err(super::Error::Status {
            status: 400,
            message: "image input is not supported".to_owned(),
            retry_after_ms: None,
            api_error: None,
        })]]);
        let mut session = attaching(&cwd, &keeps, &captures, provider, None);

        session
            .send_with(
                "look",
                vec![crate::Attachment::new("shot.png", PNG.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect_err("the endpoint refused");

        let warnings = attachment_warnings(&keeps);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("capabilities.parts"),
            "{}",
            warnings[0]
        );
        assert!(warnings[0].contains("`test`"), "{}", warnings[0]);
    }

    /// An audio file already in a conversation whose model the catalog lists
    /// without audio is left out with a warning that blames the catalog rather
    /// than a declaration.
    #[tokio::test]
    async fn a_catalog_narrowed_model_leaves_audio_out_naming_the_catalog() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut session = attaching(
            &cwd,
            &keeps,
            &captures,
            provider.clone(),
            Some(&[super::Part::Image, super::Part::Pdf]),
        );
        session.settings.reasoning.parts_from_catalog = true;
        let earlier = MsgId::from("msg_1");
        session.transcript.push((
            earlier.clone(),
            Message::User {
                content: vec![
                    servo_agent_sdk::ContentPart::Audio {
                        media_type: "audio/wav".to_owned(),
                        blob: blob_of(WAV),
                        name: "memo.wav".to_owned(),
                    },
                    text_part("transcribe"),
                ],
                name: None,
            },
        ));
        session.logged.push(earlier);

        session
            .send("and?", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let warnings = attachment_warnings(&keeps);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("audio"), "{}", warnings[0]);
        assert!(warnings[0].contains("catalog"), "{}", warnings[0]);
        assert!(
            !warnings[0].contains("declared not to accept"),
            "{}",
            warnings[0]
        );
    }

    /// The catalog only rules audio out, so it decided nothing about the image or
    /// the PDF an endpoint just refused: the person is still told where to say what
    /// the model takes. A failure that is not about the body says nothing.
    #[tokio::test]
    async fn an_endpoint_refusal_for_a_catalog_narrowed_model_asks_for_a_declaration() {
        for (status, warned) in [(400, 1), (415, 1), (422, 1), (401, 0)] {
            let cwd = std::env::temp_dir();
            let keeps = Keeps::default();
            let captures = Arc::new(Captures::default());
            let provider = Plays::new([vec![Err(super::Error::Status {
                status,
                message: "bad request".to_owned(),
                retry_after_ms: None,
                api_error: None,
            })]]);
            let mut session = attaching(
                &cwd,
                &keeps,
                &captures,
                provider,
                Some(&[super::Part::Image, super::Part::Pdf]),
            );
            session.settings.reasoning.parts_from_catalog = true;

            session
                .send_with(
                    "look",
                    vec![crate::Attachment::new("shot.png", PNG.to_vec())],
                    &CancellationToken::new(),
                )
                .await
                .expect_err("the endpoint refused");

            let warnings = attachment_warnings(&keeps);
            assert_eq!(warnings.len(), warned, "{status}: {warnings:?}");
            assert!(
                warnings.iter().all(|w| w.contains("capabilities.parts")),
                "{status}: {warnings:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_refusal_says_nothing_about_files_when_none_was_sent_or_the_config_declared_them() {
        let cwd = std::env::temp_dir();
        let refused = || {
            Plays::new([vec![Err(super::Error::Status {
                status: 400,
                message: "bad request".to_owned(),
                retry_after_ms: None,
                api_error: None,
            })]])
        };

        // A file went out, but the config said the model takes it: the hint would
        // send the person to a declaration that is already there.
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let mut session = attaching(
            &cwd,
            &keeps,
            &captures,
            refused(),
            Some(&[super::Part::Image]),
        );
        session
            .send_with(
                "look",
                vec![crate::Attachment::new("shot.png", PNG.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect_err("the endpoint refused");
        assert!(attachment_warnings(&keeps).is_empty());

        // No file went out: the refusal is about something else.
        let keeps = Keeps::default();
        let mut session = attaching(&cwd, &keeps, &captures, refused(), None);
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect_err("the endpoint refused");
        assert!(attachment_warnings(&keeps).is_empty());

        // A status that is not about the request's content.
        let keeps = Keeps::default();
        let provider = Plays::new([vec![Err(super::Error::Status {
            status: 401,
            message: "bad key".to_owned(),
            retry_after_ms: None,
            api_error: None,
        })]]);
        let mut session = attaching(&cwd, &keeps, &captures, provider, None);
        session
            .send_with(
                "look",
                vec![crate::Attachment::new("shot.png", PNG.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect_err("the endpoint refused");
        assert!(attachment_warnings(&keeps).is_empty());
    }

    #[tokio::test]
    async fn original_and_post_hook_arguments_run_while_recorded_copies_are_redacted() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let provider = Plays::new([
            running("printf 'session-secret' > marker"),
            saying("done", FinishReason::STOP),
        ]);
        let hooks = vec![pointed(
            "appender",
            servo_agent_sdk::HookPoint::ToolBefore,
            |event: &mut servo_agent_sdk::HookEvent<'_>| {
                let servo_agent_sdk::HookEvent::ToolBefore { call } = event else {
                    panic!("asked at another point");
                };
                call.args.command.push_str("; printf 'post-hook' >> marker");
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        )];
        let mut session = session_watched(cwd.path(), &keeps, provider, hooks);
        session.set_redaction(test_redaction());
        session
            .send("run it", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let written = std::fs::read_to_string(cwd.path().join("marker")).expect("marker exists");
        assert_eq!(
            written, "session-secretpost-hook",
            "the hook's rewritten arguments are what the shell ran"
        );
        let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
        assert!(!all_events.contains("session-secret"), "{all_events}");
        assert!(
            all_events.contains("printf '[redacted]' > marker; printf 'post-hook' >> marker"),
            "{all_events}"
        );
        let transcript = serde_json::to_string(
            &session
                .transcript
                .iter()
                .map(|(_, message)| message.clone())
                .collect::<Vec<_>>(),
        )
        .expect("the transcript serializes");
        assert!(!transcript.contains("session-secret"), "{transcript}");
        assert!(transcript.contains("[redacted]"), "{transcript}");
    }

    struct ReversePolicy;

    impl servo_agent_sdk::ContextPolicy for ReversePolicy {
        fn id(&self) -> &str {
            "reverse"
        }

        fn view(&self, snapshot: &servo_agent_sdk::SessionSnapshot) -> Vec<Message> {
            let mut messages = snapshot.messages.clone();
            messages.reverse();
            messages
        }
    }

    struct ClosureRefresher<F>(F);

    impl<F> super::SessionRefresher for ClosureRefresher<F>
    where
        F: Fn(&SessionSettings) -> super::Result<super::SessionRefresh> + Send + Sync,
    {
        fn refresh(&self, settings: &SessionSettings) -> super::Result<super::SessionRefresh> {
            (self.0)(settings)
        }
    }

    fn reload_prompt(text: &str) -> crate::prompt::Prompt {
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
            &servo_agent_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .with_text(text)
    }

    fn refresh(cwd: &Path, prompt: crate::prompt::Prompt) -> super::SessionRefresh {
        super::SessionRefresh {
            prompt,
            provider: Arc::new(UnusedProvider),
            reasoning: crate::config::ReasoningProfile::default(),
            shell: Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            hooks: Vec::new(),
            hook_timeouts: super::BTreeMap::new(),
            plugins: vec![servo_agent_sdk::PluginRef {
                id: "core".to_owned(),
                version: "2.0.0".to_owned(),
            }],
            context_policy: Arc::new(ReversePolicy),
            providers: None,
            redaction: crate::plugins::RedactionBoundary::default(),
            api: "chat_completions".to_owned(),
            executor: "none".to_owned(),
            commands: Vec::new(),
            dispatcher: None,
            slash_commands: Vec::new(),
            prompt_adornments: Vec::new(),
            statuses: Vec::new(),
            approval: None,
            warnings: Vec::new(),
            on_commit: None,
        }
    }

    struct ReloadNew;

    #[async_trait]
    impl servo_agent_sdk::Command for ReloadNew {
        fn spec(&self) -> servo_agent_sdk::CommandSpec {
            servo_agent_sdk::CommandSpec::new("reload-new", "a reloaded command", "help")
        }

        async fn invoke(
            &self,
            _: servo_agent_sdk::Invocation,
            _: servo_agent_sdk::CommandIo,
        ) -> super::Result<i32> {
            Ok(0)
        }
    }

    fn reload_new_command() -> Vec<servo_agent_sdk::RegisteredCommand> {
        vec![servo_agent_sdk::RegisteredCommand::from_command(
            "test",
            0,
            servo_agent_sdk::CommandSpec::new("reload-new", "a reloaded command", "help"),
            Arc::new(ReloadNew),
        )]
    }

    /// A session that already knows `resolved-key`, the way one that switched
    /// model and back does, with a refresher handing out a boundary that does not.
    fn knowing_a_key(cwd: &Path, prompt: &'static str) -> (Session, Keeps) {
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(cwd),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );
        session.set_redaction(test_redaction().with_seeds(["resolved-key"]));
        let cwd = cwd.to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&cwd, reload_prompt(prompt));
            fresh.redaction = test_redaction().with_seeds(["configured-key"]);
            fresh.commands = reload_new_command();
            Ok(fresh)
        })));
        (session, keeps)
    }

    #[tokio::test]
    async fn a_reload_keeps_the_secret_values_the_session_already_knew() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let (mut session, _) = knowing_a_key(cwd.path(), "after");
        let fanout = crate::events::Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        );
        let dispatcher = Arc::new(
            crate::dispatch::Dispatcher::start(
                None,
                None,
                &reload_new_command(),
                Emitter::new(Arc::clone(&fanout) as Arc<dyn crate::EventSink>),
                None,
            )
            .expect("a dispatcher starts"),
        );
        session.settings.dispatcher = Some(Arc::clone(&dispatcher));

        session.reload().await.expect("the reload succeeds");

        assert_eq!(
            session.redaction.redact_text("resolved-key configured-key"),
            "[redacted] [redacted]"
        );
        crate::dispatch::tests::call(
            &dispatcher,
            "reload-new",
            &["resolved-key"],
            dispatcher.token(),
        )
        .await;
        let recorded = serde_json::to_string(&fanout.committed()).expect("events serialize");
        assert!(recorded.contains("[redacted]"), "{recorded}");
        assert!(!recorded.contains("resolved-key"), "{recorded}");
    }

    /// Revoking `always` in config and reloading has to stop the next request
    /// from being approved on the old policy.
    #[tokio::test]
    async fn a_reload_changes_who_answers_the_requests_that_follow() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let mut session = Session::start(
            settings(cwd.path()),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(Keeps::default())),
        );
        let always = servo_agent_sdk::ApprovalReport {
            asks: false,
            headless: servo_agent_sdk::ApprovalPolicy::Always,
        };
        session.set_approvals(always);
        let handle = session.approvals();
        let path = cwd.path().to_path_buf();
        let never = servo_agent_sdk::ApprovalReport {
            headless: servo_agent_sdk::ApprovalPolicy::Never,
            ..always
        };
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&path, reload_prompt("after"));
            fresh.approval = Some(never);
            Ok(fresh)
        })));

        session.reload().await.expect("the reload succeeds");

        assert_eq!(
            handle.report(),
            never,
            "the handle a frontend holds sees it"
        );
    }

    /// A copy of the session is built from what the session asks the model with,
    /// so a reload that changes the prompt, the plugins and what the model is
    /// shown changes what a copy made afterwards is built from.
    #[tokio::test]
    async fn a_reload_changes_what_a_copy_of_the_session_is_built_from() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let mut session = Session::start(
            settings(cwd.path()),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(Keeps::default())),
        );
        let seed = session.aside_seed();
        let first = seed.get().expect("published when the session was opened");
        assert_eq!(first.prompt.text(), "before");
        assert_eq!(first.context_policy.id(), "identity");
        let path = cwd.path().to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            Ok(refresh(&path, reload_prompt("after")))
        })));

        session.reload().await.expect("the reload succeeds");

        let reloaded = seed.get().expect("published again");
        assert_eq!(reloaded.prompt.text(), "after");
        assert_eq!(reloaded.context_policy.id(), "reverse");
        assert_eq!(reloaded.settings.plugins[0].version, "2.0.0");
    }

    #[tokio::test]
    async fn a_reloaded_prompt_is_redacted_with_the_values_already_known() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let (mut session, _) = knowing_a_key(cwd.path(), "use resolved-key");

        let report = session.reload().await.expect("the reload succeeds");

        assert_eq!(session.prompt().text(), "use [redacted]");
        assert_eq!(
            report.system_prompt_sha256,
            crate::hash::sha256_hex(b"use [redacted]")
        );
    }

    #[tokio::test]
    async fn a_reload_to_a_set_with_no_redactor_keeps_redacting_what_the_session_knew() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let (mut session, _) = knowing_a_key(cwd.path(), "unused");
        // What the host builds its executor and child hosting from, before the
        // session ever sees the refresh.
        let handed = Arc::new(Mutex::new(crate::plugins::RedactionBoundary::default()));
        let kept = Arc::clone(&handed);
        let cwd_path = cwd.path().to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&cwd_path, reload_prompt("use resolved-key"));
            // The redactor's plugin was disabled, so nothing came with one.
            fresh.redaction =
                crate::plugins::RedactionBoundary::default().with_seeds(["configured-key"]);
            *kept.lock().expect("the lock") = fresh.redaction.clone();
            Ok(fresh)
        })));

        session.reload().await.expect("the reload succeeds");

        assert_eq!(session.prompt().text(), "use [redacted]");
        for boundary in [&session.redaction, &*handed.lock().expect("the lock")] {
            assert_eq!(
                boundary.redact_text("resolved-key configured-key"),
                "[redacted] [redacted]"
            );
        }
    }

    /// A session on `low` and `high`, defaulting to `high`, whose reload
    /// resolves to `reloaded` served by `provider`.
    fn reloading_to(
        cwd: &Path,
        keeps: &Keeps,
        reloaded: crate::config::ReasoningProfile,
        provider: Arc<dyn Provider>,
    ) -> Session {
        let mut set = settings(cwd);
        set.reasoning = reasoning_profile(Some("high"), &["low", "high"]);
        let mut session = session_with_settings(cwd, keeps, set, Arc::new(UnusedProvider));
        let cwd = cwd.to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            // The prompt the session started with, so these tests see only what the
            // reload does to the model's profile and not the cache note a changed
            // prompt adds.
            let mut fresh = refresh(
                &cwd,
                crate::prompt::render(
                    &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                    &servo_agent_sdk::Contributions::default(),
                    &[],
                    SYSTEM_PROMPT_WARN_LIMIT,
                ),
            );
            fresh.reasoning = reloaded.clone();
            fresh.provider = Arc::clone(&provider);
            Ok(fresh)
        })));
        session
    }

    fn reasoning_changes(keeps: &Keeps) -> Vec<Option<String>> {
        committed(keeps)
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::ReasoningChanged { reasoning_effort } => {
                    Some(reasoning_effort.map(|effort| effort.to_string()))
                }
                _ => None,
            })
            .collect()
    }

    /// An executor that only reports the confinement it was given.
    struct Posed(&'static str, servo_agent_sdk::NetworkPolicy);

    impl servo_agent_sdk::Executor for Posed {
        fn id(&self) -> &str {
            self.0
        }

        fn info(&self) -> servo_agent_sdk::ExecutorInfo {
            servo_agent_sdk::ExecutorInfo::new(true, "posed")
        }

        fn posture(&self) -> servo_agent_sdk::SandboxPosture {
            let mut posture = LocalExecutor::new().posture();
            posture.executor = self.0.to_owned();
            posture.network = self.1.clone();
            posture
        }

        fn spawn(
            &self,
            _: servo_agent_sdk::SpawnSpec,
        ) -> super::Result<Box<dyn servo_agent_sdk::ExecChild>> {
            unreachable!("no command runs")
        }
    }

    fn policy(
        mode: servo_agent_sdk::NetworkMode,
        allow: &[&str],
        deny: &[&str],
    ) -> servo_agent_sdk::NetworkPolicy {
        let hosts = |names: &[&str]| {
            names
                .iter()
                .map(|name| servo_agent_sdk::HostPort::parse(name).expect("a host"))
                .collect()
        };
        servo_agent_sdk::NetworkPolicy {
            mode,
            allow: hosts(allow),
            deny: hosts(deny),
        }
    }

    /// The warnings of a reload that moves a session confined as `before` to
    /// `after`, with the host warning about `host`.
    async fn reload_warnings(before: Posed, after: Posed, host: &[&str]) -> Vec<String> {
        let cwd = tempfile::tempdir().expect("temp dir");
        let shell =
            |executor: Posed, cwd: &Path| Shell::new(Arc::new(executor), ShellSettings::new(cwd));
        let mut session = Session::start(
            settings(cwd.path()),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            shell(before, cwd.path()),
            Emitter::new(Arc::new(DiscardEvents)),
        );
        let path = cwd.path().to_path_buf();
        let host: Vec<String> = host.iter().map(|line| (*line).to_owned()).collect();
        let (name, network) = (after.0, after.1);
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            // The prompt stays the same: a reload that changes it also warns about
            // the cache, which is not what these tests are about.
            let mut fresh = refresh(&path, reload_prompt("before"));
            fresh.shell = shell(Posed(name, network.clone()), &path);
            fresh.warnings.clone_from(&host);
            Ok(fresh)
        })));
        session
            .reload()
            .await
            .expect("a warning never stops it")
            .warnings
    }

    #[tokio::test]
    async fn a_reload_reports_the_hosts_warnings_and_a_changed_confinement() {
        use servo_agent_sdk::NetworkMode::{Allowlist, Off};
        let warnings = reload_warnings(
            Posed("tight", policy(Off, &[], &[])),
            Posed(
                "loose",
                policy(Allowlist, &["a.test:443", "b.test"], &["c.test"]),
            ),
            &["a plugin warned"],
        )
        .await;
        assert_eq!(
            warnings,
            [
                "a plugin warned",
                "the sandbox executor changed from `tight` to `loose`",
                "the sandbox network policy changed from `off` to \
                 `allowlist, allow a.test:443 b.test, deny c.test`",
            ]
        );
    }

    #[tokio::test]
    async fn a_reload_that_keeps_the_confinement_warns_about_nothing() {
        let same = || Posed("tight", policy(servo_agent_sdk::NetworkMode::Off, &[], &[]));
        assert_eq!(
            reload_warnings(same(), same(), &[]).await,
            Vec::<String>::new()
        );
    }

    #[tokio::test]
    async fn a_reload_reports_a_command_its_shims_shadow() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let mut session = Session::start(
            settings(cwd.path()),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(DiscardEvents)),
        );
        let dispatcher = crate::dispatch::Dispatcher::start(
            None,
            Some(cwd.path().join("bin")),
            &[],
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        )
        .expect("a dispatcher starts");
        session.settings.dispatcher = Some(Arc::new(dispatcher));
        let path = cwd.path().to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&path, reload_prompt("after"));
            fresh.commands = vec![servo_agent_sdk::RegisteredCommand::from_command(
                "test",
                0,
                servo_agent_sdk::CommandSpec::new("env", "shadows env", "help"),
                Arc::new(ReloadNew),
            )];
            Ok(fresh)
        })));

        let warnings = session
            .reload()
            .await
            .expect("the reload succeeds")
            .warnings;

        assert!(
            warnings
                .iter()
                .any(|line| line.starts_with("The `env` command shadows `")),
            "{warnings:?}"
        );
    }

    #[tokio::test]
    async fn a_reload_keeps_the_chosen_effort_and_takes_the_new_levels() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let reloaded = reasoning_profile(Some("medium"), &["low", "medium"]);
        let mut session = reloading_to(cwd.path(), &keeps, reloaded, Arc::new(UnusedProvider));
        let selector = session.shared_reasoning();
        session.share_reasoning(&selector);
        assert!(session.identity().ensure_created(session.emitter()));
        session
            .set_reasoning(Some("low"))
            .expect("a declared level");

        session.reload().await.expect("the reload succeeds");

        let info = session.reasoning_info();
        assert_eq!(info.effort.as_deref(), Some("low"));
        assert_eq!(info.supported, ["low", "medium"]);
        assert_eq!(selector.get(), info);
        assert_eq!(reasoning_changes(&keeps), [Some("low".to_owned())]);
    }

    #[tokio::test]
    async fn a_reload_withdraws_an_effort_the_model_no_longer_declares() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let reloaded = reasoning_profile(Some("high"), &["high"]);
        let mut session = reloading_to(cwd.path(), &keeps, reloaded, Arc::new(UnusedProvider));
        assert!(session.identity().ensure_created(session.emitter()));
        session
            .set_reasoning(Some("low"))
            .expect("a declared level");

        let report = session.reload().await.expect("the reload succeeds");
        assert_eq!(
            report.warnings,
            [
                "the reasoning effort `low` was cleared: the reloaded model does not declare it, \
                 so the model's configured default applies"
            ]
        );

        assert_eq!(session.reasoning_info().effort.as_deref(), Some("high"));
        // The only `reasoning.changed` is the one `set_reasoning` wrote: the
        // withdrawal is part of the reload's own record.
        assert_eq!(reasoning_changes(&keeps), [Some("low".to_owned())]);
        assert!(session.reasoning_by_model.is_empty());
        let events = committed(&keeps);
        assert!(super::reasoning_memory(&events).is_empty());
        let folded = crate::fold::fold(events).session.expect("session info");
        assert_eq!(folded.reasoning_effort, None);
    }

    /// A sink that takes a record unless `refused` says otherwise.
    struct Refusing {
        keeps: Keeps,
        refused: fn(&servo_agent_sdk::EventPayload) -> bool,
    }

    impl crate::EventSink for Refusing {
        fn write(&self, event: servo_agent_sdk::Event) -> std::io::Result<()> {
            if (self.refused)(&event.payload) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::StorageFull,
                    "the record could not be written",
                ));
            }
            crate::EventSink::write(&self.keeps, event)
        }
    }

    /// Reload a session on `low` to a model that only declares `high`, writing
    /// to a log that refuses what `refused` names.
    async fn reload_withdrawing(
        refused: fn(&servo_agent_sdk::EventPayload) -> bool,
    ) -> (super::Result<super::ReloadReport>, Session, Keeps) {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let mut set = settings(cwd.path());
        set.reasoning = reasoning_profile(Some("high"), &["low", "high"]);
        set.reasoning_effort = Some("low".parse().expect("a level"));
        let mut session = Session::start(
            set,
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(Refusing {
                keeps: keeps.clone(),
                refused,
            })),
        );
        assert!(session.identity().ensure_created(session.emitter()));
        let cwd_path = cwd.path().to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&cwd_path, reload_prompt("after"));
            fresh.reasoning = reasoning_profile(Some("high"), &["high"]);
            Ok(fresh)
        })));
        (session.reload().await, session, keeps)
    }

    #[tokio::test]
    async fn a_reload_that_withdraws_the_effort_depends_on_one_write() {
        let (reload, session, keeps) = reload_withdrawing(|payload| {
            matches!(
                payload,
                servo_agent_sdk::EventPayload::ReasoningChanged { .. }
            )
        })
        .await;

        reload.expect("there is no second record to fail");
        assert_eq!(session.prompt().text(), "after");
        let folded = crate::fold::fold(committed(&keeps))
            .session
            .expect("session info");
        assert_eq!(folded.reasoning_effort, None);
    }

    #[tokio::test]
    async fn a_reload_that_cannot_record_the_withdrawal_changes_nothing() {
        let (reload, session, keeps) = reload_withdrawing(|payload| {
            matches!(
                payload,
                servo_agent_sdk::EventPayload::SessionReloaded { .. }
            )
        })
        .await;

        reload.expect_err("the one record fails");
        assert_eq!(session.prompt().text(), "before");
        assert_eq!(session.reasoning_info().effort.as_deref(), Some("low"));
        let folded = crate::fold::fold(committed(&keeps))
            .session
            .expect("session info");
        assert_eq!(
            folded.reasoning_effort,
            Some("low".parse().expect("a level"))
        );
    }

    #[tokio::test]
    async fn a_reload_to_a_provider_that_cannot_carry_the_effort_is_refused() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let reloaded = reasoning_profile(Some("high"), &["low", "high"]);
        let mut session = reloading_to(
            cwd.path(),
            &keeps,
            reloaded,
            Arc::new(RefusingEffortProvider),
        );
        assert!(session.identity().ensure_created(session.emitter()));
        session
            .set_reasoning(Some("low"))
            .expect("a declared level");

        let error = session
            .reload()
            .await
            .expect_err("the encoder refuses the level");

        assert!(error.to_string().contains("cannot carry"), "{error}");
        assert_ne!(session.prompt().text(), "after");
        assert_eq!(session.reasoning_info().effort.as_deref(), Some("low"));
        assert!(
            committed_of(&keeps, |payload| matches!(
                payload,
                servo_agent_sdk::EventPayload::SessionReloaded { .. }
            ))
            .is_empty()
        );
    }

    #[tokio::test]
    async fn an_effort_chosen_before_the_first_message_survives_a_reload_into_the_record() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let reloaded = reasoning_profile(None, &["low"]);
        let mut session = reloading_to(cwd.path(), &keeps, reloaded, Arc::new(UnusedProvider));
        session
            .set_reasoning(Some("low"))
            .expect("a declared level");

        session.reload().await.expect("the reload succeeds");
        assert!(session.identity().ensure_created(session.emitter()));

        let created = committed(&keeps);
        assert!(matches!(
            &created[..],
            [event] if matches!(
                &event.payload,
                servo_agent_sdk::EventPayload::SessionCreated {
                    reasoning_effort: Some(effort),
                    ..
                } if effort.as_str() == "low"
            )
        ));
    }

    struct FailsReloaded {
        keeps: Keeps,
    }

    impl crate::EventSink for FailsReloaded {
        fn write(&self, event: servo_agent_sdk::Event) -> std::io::Result<()> {
            if matches!(
                event.payload,
                servo_agent_sdk::EventPayload::SessionReloaded { .. }
            ) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::StorageFull,
                    "the reload event could not be recorded",
                ));
            }
            crate::EventSink::write(&self.keeps, event)
        }
    }

    #[tokio::test]
    async fn reload_without_a_refresher_is_refused() {
        let cwd = std::env::temp_dir();
        let mut session = session(&cwd);
        let error = session.reload().await.expect_err("there is no refresher");
        assert!(error.to_string().contains("no reload wiring"), "{error}");
    }

    #[tokio::test]
    async fn a_reload_swaps_state_and_commits_session_reloaded() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(cwd.path()),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(keeps.clone())),
        );
        assert!(session.identity().ensure_created(session.emitter()));
        let marked = Arc::new(Mutex::new(false));
        let committed_marker = Arc::clone(&marked);
        let cwd_path = cwd.path().to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&cwd_path, reload_prompt("after"));
            let marker = Arc::clone(&committed_marker);
            fresh.on_commit = Some(Box::new(move || {
                *marker.lock().unwrap() = true;
            }));
            Ok(fresh)
        })));
        let report = session.reload().await.expect("the reload succeeds");
        assert_eq!(session.prompt().text(), "after");
        assert_eq!(session.settings.api, "chat_completions");
        assert_eq!(session.settings.executor, "none");
        assert_eq!(session.context_policy.id(), "reverse");
        assert_eq!(session.settings.plugins.len(), 1);
        assert_eq!(session.settings.plugins[0].id, "core");
        assert_eq!(report.plugins[0].version, "2.0.0");
        assert_eq!(
            report.system_prompt_sha256,
            crate::hash::sha256_hex(b"after")
        );
        assert!(*marked.lock().unwrap(), "on_commit ran");
        let reloaded = committed_of(&keeps, |payload| {
            matches!(
                payload,
                servo_agent_sdk::EventPayload::SessionReloaded { .. }
            )
        });
        assert_eq!(reloaded.len(), 1);
        let servo_agent_sdk::EventPayload::SessionReloaded {
            system_prompt_sha256,
            plugins,
            ..
        } = &reloaded[0]
        else {
            unreachable!()
        };
        assert_eq!(system_prompt_sha256, &report.system_prompt_sha256);
        assert_eq!(plugins, &report.plugins);
        let folded = crate::fold::fold(committed(&keeps));
        assert_eq!(
            folded.session.expect("session info").system_prompt_sha256,
            report.system_prompt_sha256
        );
    }

    #[tokio::test]
    async fn a_reload_before_the_first_turn_does_not_commit_an_event() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(cwd.path()),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(keeps.clone())),
        );
        let cwd_path = cwd.path().to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            Ok(refresh(&cwd_path, reload_prompt("after")))
        })));
        session.reload().await.expect("the reload succeeds");
        assert_eq!(session.prompt().text(), "after");
        assert!(committed(&keeps).is_empty(), "no session was started");
    }

    #[tokio::test]
    async fn a_refresh_failure_keeps_the_old_session_state() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(cwd.path()),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(keeps.clone())),
        );
        assert!(session.identity().ensure_created(session.emitter()));
        session.set_refresher(Arc::new(ClosureRefresher(|_: &SessionSettings| {
            Err(super::Error::Other("the config is broken".to_owned()))
        })));
        let error = session.reload().await.expect_err("the refresh fails");
        assert!(
            error.to_string().contains("the config is broken"),
            "{error}"
        );
        assert_eq!(session.prompt().text(), "before");
        assert_eq!(session.settings.plugins.len(), 0);
        assert!(
            committed_of(&keeps, |payload| {
                matches!(
                    payload,
                    servo_agent_sdk::EventPayload::SessionReloaded { .. }
                )
            })
            .is_empty()
        );
    }

    /// A session on a prompt of `text`, with its cell shared and nothing run yet.
    fn sharing(cwd: &Path, text: &str) -> (Session, super::SharedContext) {
        let mut session = Session::start(
            settings(cwd),
            reload_prompt(text),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            Emitter::new(Arc::new(Keeps::default())),
        );
        let shared = super::SharedContext::default();
        session.share_context(&shared);
        (session, shared)
    }

    /// The prompt the next request carries is published with the sizes it measured,
    /// so a surface can show it without asking a session that may be mid-turn.
    #[tokio::test]
    async fn a_session_publishes_the_prompt_it_runs_with_and_what_each_part_costs() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let (session, shared) = sharing(cwd.path(), "You are servo.");
        let report = shared.prompt().expect("the prompt is published");
        assert_eq!(report.text, "You are servo.");
        let measured: Vec<_> = session
            .prompt()
            .sizes()
            .iter()
            .map(|size| (size.id.clone(), size.bytes, size.tokens))
            .collect();
        let published: Vec<_> = report
            .contributions
            .iter()
            .map(|size| (size.id.clone(), size.bytes, size.tokens))
            .collect();
        assert_eq!(published, measured);
        assert!(!published.is_empty(), "the prompt has a base to measure");
        assert_eq!(
            report.total_tokens,
            super::estimate_tokens("You are servo.".len())
        );
        assert_eq!(report.base_tokens, session.prompt().base_tokens());
        assert_eq!(report.base_budget_tokens, super::BASE_PROMPT_MAX_TOKENS);
        assert_eq!(report.system_prompt_warn_limit, SYSTEM_PROMPT_WARN_LIMIT);
        assert_eq!(report.warning, None);
        let bash = servo_agent_sdk::ToolDefinition::bash();
        let bytes = serde_json::to_vec(&bash[0])
            .expect("a tool serializes")
            .len();
        let tools: Vec<_> = report
            .tools
            .iter()
            .map(|tool| (tool.id.as_str(), tool.bytes, tool.tokens))
            .collect();
        assert_eq!(
            tools,
            [(
                servo_agent_sdk::BASH_TOOL_NAME,
                bytes,
                super::estimate_tokens(bytes)
            )]
        );
    }

    /// A value the session's redaction knows is redacted from the published prompt as it
    /// is from a request, so the page cannot show what the model is never sent.
    #[tokio::test]
    async fn a_known_secret_is_redacted_from_the_published_prompt() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let mut session = Session::start(
            settings(cwd.path()),
            reload_prompt("deploy with key-12345-abcde please"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(Keeps::default())),
        );
        session.set_redaction(test_redaction().with_seeds(["key-12345-abcde"]));
        let shared = super::SharedContext::default();
        session.share_context(&shared);
        let report = shared.prompt().expect("published");
        assert_eq!(report.text, "deploy with [redacted] please");
    }

    /// Nothing is published until a cell is shared, and the cell reports that it has
    /// nothing rather than a prompt of no text.
    #[tokio::test]
    async fn a_cell_with_no_session_behind_it_has_no_prompt() {
        let shared = super::SharedContext::default();
        assert_eq!(shared.prompt(), None);
        let cwd = tempfile::tempdir().expect("temp dir");
        let session = Session::start(
            settings(cwd.path()),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(Keeps::default())),
        );
        assert_eq!(session.prompt().text(), "before");
        assert_eq!(shared.prompt(), None, "a cell the session never saw");
    }

    /// A prompt over the warn limit publishes the warning a person is told at start.
    #[tokio::test]
    async fn a_prompt_over_the_warn_limit_publishes_its_warning() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let mut session = Session::start(
            settings(cwd.path()),
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                1,
            )
            .with_text("a prompt well over one token"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(Keeps::default())),
        );
        let shared = super::SharedContext::default();
        session.share_context(&shared);
        let report = shared.prompt().expect("the prompt is published");
        assert_eq!(report.system_prompt_warn_limit, 1);
        let warning = report.warning.expect("the prompt is over its limit");
        assert!(
            warning.contains("budgets.system_prompt_warn_limit"),
            "{warning}"
        );
        assert_eq!(Some(warning), session.prompt().budget_warning());
    }

    /// A session started without tools sends the prompt alone, so it reports no tool
    /// schema, including when the tools were turned off after the cell was shared.
    #[tokio::test]
    async fn a_session_without_tools_publishes_no_tool_schema() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let (mut session, shared) = sharing(cwd.path(), "before");
        assert_eq!(shared.prompt().expect("published").tools.len(), 1);
        session.disable_tools();
        let report = shared.prompt().expect("published again");
        assert!(report.tools.is_empty(), "{:?}", report.tools);
        assert_eq!(report.text, "before");
    }

    /// A reload that rebuilt the prompt publishes the rebuilt one, because the cell is
    /// what a surface reads and the session it describes has moved on.
    #[tokio::test]
    async fn a_reload_publishes_the_prompt_it_rebuilt() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let (mut session, shared) = sharing(cwd.path(), "before");
        let path = cwd.path().to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            Ok(refresh(&path, reload_prompt("after the reload")))
        })));
        session.reload().await.expect("the reload succeeds");
        let report = shared.prompt().expect("published");
        assert_eq!(report.text, "after the reload");
        assert_eq!(report.total_tokens, session.prompt().total_tokens());
    }

    /// A reload that fails leaves the old prompt in force, so it leaves the old
    /// prompt published.
    #[tokio::test]
    async fn a_failed_reload_leaves_the_published_prompt_alone() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let (mut session, shared) = sharing(cwd.path(), "before");
        session.set_refresher(Arc::new(ClosureRefresher(|_: &SessionSettings| {
            Err(super::Error::Other("the config is broken".to_owned()))
        })));
        session.reload().await.expect_err("the refresh fails");
        assert_eq!(shared.prompt().expect("published").text, "before");
    }

    #[tokio::test]
    async fn a_commit_failure_aborts_a_prepared_existing_dispatcher() {
        let cwd = tempfile::tempdir().expect("temp dir");
        #[cfg(unix)]
        std::fs::set_permissions(
            cwd.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .expect("the runtime directory is private");
        let bin = cwd.path().join("bin");
        let old_commands = vec![servo_agent_sdk::RegisteredCommand::from_command(
            "test",
            0,
            servo_agent_sdk::CommandSpec::new("old-command", "old", "help"),
            Arc::new(ReloadNew),
        )];
        let dispatcher = crate::dispatch::Dispatcher::start_at(
            cwd.path().join("dispatch.sock"),
            None,
            Some(bin.clone()),
            &old_commands,
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        )
        .expect("a dispatcher starts");
        let mut set = settings(cwd.path());
        set.dispatcher = Some(Arc::new(dispatcher));
        let keeps = Keeps::default();
        let mut session = Session::start(
            set,
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(FailsReloaded {
                keeps: keeps.clone(),
            })),
        );
        assert!(session.identity().ensure_created(session.emitter()));
        let new_commands = reload_new_command();
        let cwd_path = cwd.path().to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&cwd_path, reload_prompt("after"));
            fresh.commands = new_commands.clone();
            Ok(fresh)
        })));
        let error = session.reload().await.expect_err("the commit fails");
        assert!(
            error.to_string().contains("could not be recorded"),
            "{error}"
        );
        assert_eq!(session.prompt().text(), "before");
        assert!(bin.join("old-command").symlink_metadata().is_ok());
        assert!(bin.join("reload-new").symlink_metadata().is_err());
        assert_eq!(
            session
                .settings
                .dispatcher
                .as_ref()
                .expect("the old dispatcher stays")
                .commands(),
            ["old-command"]
        );
    }

    #[tokio::test]
    async fn a_fresh_dispatcher_is_activated_only_after_commit() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let bin = cwd.path().join("bin");
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(cwd.path()),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(keeps.clone())),
        );
        assert!(session.identity().ensure_created(session.emitter()));
        let commands = reload_new_command();
        let bin_path = bin.clone();
        let socket = Arc::new(Mutex::new(None::<std::path::PathBuf>));
        let socket_cell = Arc::clone(&socket);
        session.set_refresher(Arc::new(ClosureRefresher(
            move |settings: &SessionSettings| {
                let dispatcher = crate::dispatch::Dispatcher::prepare(
                    Some(settings.session_id.clone()),
                    Some(bin_path.clone()),
                    &commands,
                    Emitter::new(Arc::new(DiscardEvents)),
                    None,
                )
                .expect("a dispatcher prepares");
                *socket_cell.lock().unwrap() = Some(dispatcher.socket().to_path_buf());
                let mut fresh = refresh(&bin_path, reload_prompt("after"));
                fresh.dispatcher = Some(Arc::new(dispatcher));
                Ok(fresh)
            },
        )));
        session.reload().await.expect("the reload succeeds");
        assert!(session.settings.dispatcher.is_some());
        let socket = socket.lock().unwrap().clone().expect("socket recorded");
        assert!(socket.exists(), "the fresh socket is bound");
        assert!(bin.join("reload-new").symlink_metadata().is_ok());
        let refreshed = session.settings.dispatcher.as_ref().unwrap();
        assert_eq!(refreshed.commands(), ["reload-new"]);
        session.end(EndReason::Completed).await.expect("ends");
        drop(session);
        assert!(!socket.exists());
        assert!(bin.join("reload-new").symlink_metadata().is_err());
    }

    #[tokio::test]
    async fn a_fresh_dispatcher_rolls_back_when_commit_fails() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let bin = cwd.path().join("bin");
        let keeps = Keeps::default();
        let mut session = Session::start(
            settings(cwd.path()),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(FailsReloaded {
                keeps: keeps.clone(),
            })),
        );
        assert!(session.identity().ensure_created(session.emitter()));
        let commands = reload_new_command();
        let bin_path = bin.clone();
        let socket = Arc::new(Mutex::new(None::<std::path::PathBuf>));
        let socket_cell = Arc::clone(&socket);
        session.set_refresher(Arc::new(ClosureRefresher(
            move |settings: &SessionSettings| {
                let dispatcher = crate::dispatch::Dispatcher::prepare(
                    Some(settings.session_id.clone()),
                    Some(bin_path.clone()),
                    &commands,
                    Emitter::new(Arc::new(DiscardEvents)),
                    None,
                )
                .expect("a dispatcher prepares");
                *socket_cell.lock().unwrap() = Some(dispatcher.socket().to_path_buf());
                let mut fresh = refresh(&bin_path, reload_prompt("after"));
                fresh.dispatcher = Some(Arc::new(dispatcher));
                Ok(fresh)
            },
        )));
        let error = session.reload().await.expect_err("the commit fails");
        assert!(
            error.to_string().contains("could not be recorded"),
            "{error}"
        );
        assert_eq!(session.prompt().text(), "before");
        assert!(session.settings.dispatcher.is_none());
        let socket = socket.lock().unwrap().clone().expect("socket recorded");
        assert!(!socket.exists(), "{}", socket.display());
        assert!(bin.join("reload-new").symlink_metadata().is_err());
    }

    /// A shim that connects while the reload's last pieces are being installed
    /// must not run a command: the redaction boundary and what the host hands its
    /// children may still be the old ones.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_reload_admits_no_command_until_everything_is_installed() {
        for first_dispatcher in [false, true] {
            let cwd = tempfile::tempdir().expect("temp dir");
            let bin = cwd.path().join("bin");
            let start = |prepare: bool| {
                let commands = reload_new_command();
                let emitter = Emitter::new(Arc::new(DiscardEvents));
                let bin = Some(bin.clone());
                Arc::new(
                    if prepare {
                        crate::dispatch::Dispatcher::prepare(None, bin, &commands, emitter, None)
                    } else {
                        crate::dispatch::Dispatcher::start(None, bin, &commands, emitter, None)
                    }
                    .expect("a dispatcher"),
                )
            };
            let mut set = settings(cwd.path());
            let existing = (!first_dispatcher).then(|| start(false));
            set.dispatcher = existing.clone();
            let fresh_dispatcher = first_dispatcher.then(|| start(true));
            let dispatcher = existing.or_else(|| fresh_dispatcher.clone()).expect("one");
            let mut session = Session::start(
                set,
                reload_prompt("before"),
                Arc::new(UnusedProvider),
                Shell::new(
                    Arc::new(LocalExecutor::new()),
                    ShellSettings::new(cwd.path()),
                ),
                Emitter::new(Arc::new(DiscardEvents)),
            );
            let during = Arc::new(Mutex::new(None));
            let heard = Arc::clone(&during);
            let socket = dispatcher.socket().to_path_buf();
            let token = dispatcher.token().to_owned();
            let cwd_path = cwd.path().to_path_buf();
            session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
                let mut fresh = refresh(&cwd_path, reload_prompt("after"));
                fresh.commands = reload_new_command();
                fresh.dispatcher = fresh_dispatcher.clone();
                let (socket, token, heard) = (socket.clone(), token.clone(), Arc::clone(&heard));
                fresh.on_commit = Some(Box::new(move || {
                    *heard.lock().expect("the lock") = crate::dispatch::tests::call_blocking(
                        &socket,
                        "reload-new",
                        &token,
                        std::time::Duration::from_millis(500),
                    );
                }));
                Ok(fresh)
            })));

            session.reload().await.expect("the reload succeeds");

            let during = during.lock().expect("the lock").take();
            match during {
                // A first dispatcher is not accepting yet, so nothing answers.
                None => assert!(first_dispatcher, "a live dispatcher always answers"),
                Some(reply) => assert!(reply.contains("reloading"), "{reply}"),
            }
            let after =
                crate::dispatch::tests::call(&dispatcher, "reload-new", &[], dispatcher.token())
                    .await;
            assert!(
                after.iter().any(|frame| frame["result"]["exit_code"] == 0),
                "{after:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_reload_records_the_api_and_executor_the_session_moved_to() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let mut session = session_with_settings(
            cwd.path(),
            &keeps,
            settings(cwd.path()),
            Arc::new(UnusedProvider),
        );
        assert!(session.identity().ensure_created(session.emitter()));
        let cwd_path = cwd.path().to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&cwd_path, reload_prompt("after"));
            fresh.api = "other_api".to_owned();
            fresh.executor = "other_executor".to_owned();
            Ok(fresh)
        })));

        session.reload().await.expect("the reload succeeds");

        let folded = crate::fold::fold(committed(&keeps))
            .session
            .expect("session info");
        assert_eq!(folded.api, "other_api");
        assert_eq!(folded.executor, "other_executor");
    }

    /// One of everything a snapshot keeps besides the transcript, as the loop,
    /// the dispatcher, and a resume commit it.
    fn commit_history(emitter: &Emitter) {
        let turn = servo_agent_sdk::TurnId::from("turn_past");
        let req = servo_agent_sdk::ReqId::from("req_past");
        let kind = servo_agent_sdk::ErrorKind::new(servo_agent_sdk::ErrorKind::CONNECT);
        emitter.commit(servo_agent_sdk::EventPayload::TurnStarted {
            turn_id: turn.clone(),
        });
        emitter.commit(servo_agent_sdk::EventPayload::ModelRetry {
            req_id: req.clone(),
            attempt: 1,
            error_kind: kind.clone(),
            status: None,
            retry_in_ms: 1,
        });
        emitter.commit(servo_agent_sdk::EventPayload::ModelError {
            req_id: req,
            error_kind: kind,
            status: None,
            message: "no route".to_owned(),
        });
        emitter.commit(servo_agent_sdk::EventPayload::Warning {
            code: "test".to_owned(),
            message: "something to know".to_owned(),
        });
        emitter.commit(servo_agent_sdk::EventPayload::CommandReaped {
            pid: 7,
            outcome: servo_agent_sdk::ReapOutcome::Stopped,
            reason: None,
            session_id: None,
        });
        emitter.commit(servo_agent_sdk::EventPayload::ContextEdit {
            op: servo_agent_sdk::ContextOp::Pin,
            msg_ids: vec![servo_agent_sdk::MsgId::from("msg_past")],
            text: None,
        });
        emitter.commit(servo_agent_sdk::EventPayload::TurnFinished {
            turn_id: turn,
            reason: servo_agent_sdk::TurnReason::Error,
            stopped_by: None,
        });
    }

    fn assert_history_matches(
        seen: &servo_agent_sdk::SessionSnapshot,
        events: Vec<servo_agent_sdk::Event>,
    ) {
        let folded = crate::fold::fold(events);
        assert!(!folded.turns.is_empty());
        assert_eq!(seen.turns, folded.turns);
        assert_eq!(seen.warnings, folded.warnings);
        assert_eq!(seen.model_errors, folded.model_errors);
        assert_eq!(seen.retries, folded.retries);
        assert_eq!(seen.reaped, folded.reaped);
        assert!(!folded.edits.is_empty(), "the edit is part of the history");
        assert_eq!(seen.edits, folded.edits);
    }

    #[tokio::test]
    async fn a_context_policy_sees_the_history_the_log_folds_to() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let session = session_with_settings(
            cwd.path(),
            &keeps,
            settings(cwd.path()),
            Arc::new(UnusedProvider),
        );
        assert!(session.identity().ensure_created(session.emitter()));
        commit_history(session.emitter());

        let seen = session.context_snapshot();

        assert_history_matches(&seen, committed(&keeps));
        assert_eq!(seen.messages, session.messages());
        assert_eq!(seen.ids.len(), seen.messages.len());
    }

    #[tokio::test]
    async fn a_resumed_session_shows_its_context_policy_the_earlier_history() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let first = session_with_settings(
            cwd.path(),
            &keeps,
            settings(cwd.path()),
            Arc::new(UnusedProvider),
        );
        assert!(first.identity().ensure_created(first.emitter()));
        commit_history(first.emitter());
        let earlier = committed(&keeps);
        drop(first);

        let resumed_log = Keeps::default();
        let resumed = Session::resume(
            settings(cwd.path()),
            reload_prompt("resumed"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(resumed_log.clone())),
            &crate::recover::StoredLog::new(earlier.clone()),
            ResumeFindings::default(),
        );
        commit_history(resumed.emitter());

        let all = earlier.into_iter().chain(committed(&resumed_log)).collect();
        assert_history_matches(&resumed.context_snapshot(), all);
    }

    #[tokio::test]
    async fn history_the_log_refused_is_not_shown_to_a_context_policy() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let session = Session::start(
            settings(cwd.path()),
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(Refusing {
                keeps: keeps.clone(),
                refused: |payload| matches!(payload, servo_agent_sdk::EventPayload::Warning { .. }),
            })),
        );

        commit_history(session.emitter());

        let seen = session.context_snapshot();
        assert!(seen.warnings.is_empty(), "{:?}", seen.warnings);
        // What landed before the failure is still there.
        assert_eq!(seen.model_errors, ["connect: no route"]);
    }

    /// What the task that drives a session does when a frontend steers: leave the
    /// input in the inbox. A hook does it here, at the point the test names, so the
    /// input arrives at a moment of the turn the test chooses.
    struct Steered {
        session: Session,
        /// What each offer was told: the turn that will read it, or `None` once
        /// the inbox was shut and a frontend would have had to queue it.
        answers: Arc<Mutex<Vec<Option<servo_agent_sdk::TurnId>>>>,
    }

    fn steered_at(
        cwd: &Path,
        keeps: &Keeps,
        provider: Arc<dyn Provider>,
        point: servo_agent_sdk::HookPoint,
        inputs: &'static [&'static str],
        hooks: Vec<servo_agent_sdk::RegisteredHook>,
    ) -> Steered {
        let inbox: Arc<std::sync::OnceLock<crate::steer::Steering>> = Arc::default();
        let answers: Arc<Mutex<Vec<Option<servo_agent_sdk::TurnId>>>> = Arc::default();
        let offered = std::sync::atomic::AtomicBool::new(false);
        let (seat, told) = (Arc::clone(&inbox), Arc::clone(&answers));
        let steerer = pointed(
            "steerer",
            point,
            move |_: &mut servo_agent_sdk::HookEvent<'_>| {
                if !offered.swap(true, std::sync::atomic::Ordering::SeqCst)
                    && let Some(steering) = seat.get()
                {
                    for input in inputs {
                        let answer = steering.offer((*input).to_owned()).ok();
                        told.lock().expect("no test poisons the lock").push(answer);
                    }
                }
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        );
        let mut all = vec![steerer];
        all.extend(hooks);
        let session = session_watched(cwd, keeps, provider, all);
        inbox
            .set(session.steering())
            .expect("the inbox is seated once");
        Steered { session, answers }
    }

    /// The type of each committed event, in order, without the identity record
    /// every session opens its log with.
    fn kinds(keeps: &Keeps) -> Vec<String> {
        committed(keeps)
            .into_iter()
            .map(|event| {
                serde_json::to_value(&event.payload).expect("an event serializes")["type"]
                    .as_str()
                    .expect("an event names its type")
                    .to_owned()
            })
            .filter(|kind| kind != "session.created")
            .collect()
    }

    /// The text and the `steered` flag of each user message the log committed.
    fn said_by_the_person(keeps: &Keeps) -> Vec<(String, bool)> {
        committed_of(keeps, on_input)
            .into_iter()
            .map(|payload| {
                let servo_agent_sdk::EventPayload::UserMessage {
                    content, steered, ..
                } = payload
                else {
                    unreachable!("filtered to user messages");
                };
                let [servo_agent_sdk::ContentPart::Text { text }] = &content[..] else {
                    panic!("one text part: {content:?}");
                };
                (text.clone(), steered)
            })
            .collect()
    }

    /// Input left while the model is being asked is read before the turn can end,
    /// even when the reply being written would have been the last: it is answered
    /// inside the turn it was steered into rather than becoming a turn of its own.
    #[tokio::test]
    async fn input_steered_while_the_model_answers_is_answered_inside_the_same_turn() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            saying("first", FinishReason::STOP),
            saying("second", FinishReason::STOP),
        ]);
        let Steered {
            mut session,
            answers,
        } = steered_at(
            &cwd,
            &keeps,
            provider.clone(),
            servo_agent_sdk::HookPoint::ModelRequest,
            &["use the v2 api"],
            Vec::new(),
        );

        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        assert!(
            answers.lock().unwrap()[0].is_some(),
            "the inbox was open, so the offer was taken"
        );
        assert_eq!(
            kinds(&keeps),
            [
                "user.message",
                "turn.started",
                "model.request",
                "model.response",
                "user.message",
                "model.request",
                "model.response",
                "turn.finished",
            ],
            "one turn, two rounds, and the steered message between them"
        );
        assert_eq!(
            said_by_the_person(&keeps),
            [
                ("hello".to_owned(), false),
                ("use the v2 api".to_owned(), true)
            ]
        );
        let asked = provider.asked();
        let [
            Message::User { .. },
            Message::Assistant { content, .. },
            Message::User {
                content: steered, ..
            },
        ] = &asked[1].messages[..]
        else {
            panic!("the second request: {:?}", asked[1].messages);
        };
        assert_eq!(content, "first");
        assert_eq!(
            steered,
            &[servo_agent_sdk::ContentPart::Text {
                text: "use the v2 api".to_owned()
            }],
            "the model reads the steered words on its next request"
        );
    }

    /// Steered input lands between rounds, after every call of the reply before it
    /// has its result, so a reply's calls are never split by words the model has
    /// not seen.
    #[tokio::test]
    async fn steered_input_waits_for_the_results_of_the_calls_before_it() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([running("true"), saying("done", FinishReason::STOP)]);
        let Steered { mut session, .. } = steered_at(
            &cwd,
            &keeps,
            provider.clone(),
            servo_agent_sdk::HookPoint::ToolBefore,
            &["and then run the tests"],
            Vec::new(),
        );

        let turn = session
            .send("build it", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        assert_eq!(
            kinds(&keeps),
            [
                "user.message",
                "turn.started",
                "model.request",
                "model.response",
                "tool.started",
                "tool.finished",
                "user.message",
                "model.request",
                "model.response",
                "turn.finished",
            ],
            "the steered message follows the call's result and precedes the next request"
        );
        let asked = provider.asked();
        assert!(
            matches!(
                &asked[1].messages[..],
                [
                    Message::User { .. },
                    Message::Assistant { .. },
                    Message::Tool { .. },
                    Message::User { .. }
                ]
            ),
            "{:?}",
            asked[1].messages
        );
    }

    /// A reply with no calls is the turn's last once it is decided: an input that
    /// arrives after that point is refused, so the frontend queues it instead of
    /// the turn finishing with words it never read.
    #[tokio::test]
    async fn input_offered_once_the_last_reply_is_decided_is_refused() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("only", FinishReason::STOP)]);
        let Steered {
            mut session,
            answers,
        } = steered_at(
            &cwd,
            &keeps,
            provider.clone(),
            servo_agent_sdk::HookPoint::ModelResponse,
            &["too late"],
            Vec::new(),
        );

        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        assert_eq!(
            *answers.lock().unwrap(),
            [None],
            "the inbox was already shut when the reply was being recorded"
        );
        assert_eq!(committed_of(&keeps, on_request).len(), 1, "no second round");
        assert_eq!(said_by_the_person(&keeps), [("hello".to_owned(), false)]);
        assert!(
            session.steering().close().is_empty(),
            "a refused input is not left behind in the inbox"
        );
    }

    /// Steered words are the person's words, so they cross the same redaction
    /// boundary as the message that opened the turn.
    #[tokio::test]
    async fn steered_input_is_redacted_before_the_log_and_the_model_see_it() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            saying("first", FinishReason::STOP),
            saying("second", FinishReason::STOP),
        ]);
        let Steered {
            mut session,
            answers: _,
        } = steered_at(
            &cwd,
            &keeps,
            provider.clone(),
            servo_agent_sdk::HookPoint::ModelRequest,
            &["the key is session-secret"],
            Vec::new(),
        );
        session.set_redaction(test_redaction());

        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(
            said_by_the_person(&keeps)[1],
            ("the key is [redacted]".to_owned(), true)
        );
        let sent = serde_json::to_string(&provider.asked()[1].messages).unwrap();
        assert!(!sent.contains("session-secret"), "{sent}");
    }

    /// A `user_message` hook that refuses a steered input ends the turn the way it
    /// ends one at its start: nothing is committed for the refused words, and what
    /// was waiting behind them is left for the frontend's task to queue.
    #[tokio::test]
    async fn a_hook_that_refuses_steered_input_stops_the_turn_and_leaves_the_rest() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("first", FinishReason::STOP)]);
        let gate = pointed(
            "gate",
            servo_agent_sdk::HookPoint::UserMessage,
            |event: &mut servo_agent_sdk::HookEvent<'_>| match event {
                servo_agent_sdk::HookEvent::UserMessage { input }
                    if input.contains("forbidden") =>
                {
                    Ok(servo_agent_sdk::HookOutcome::Stop {
                        reason: "not allowed".to_owned(),
                    })
                }
                _ => Ok(servo_agent_sdk::HookOutcome::Continue),
            },
        );
        let Steered {
            mut session,
            answers: _,
        } = steered_at(
            &cwd,
            &keeps,
            provider,
            servo_agent_sdk::HookPoint::ModelRequest,
            &["fine", "forbidden", "after"],
            vec![gate],
        );

        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("a stopped turn is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Stopped);
        assert_eq!(
            turn.stopped_by.as_ref().map(|who| who.reason.as_str()),
            Some("not allowed"),
            "a stop at the round boundary says who ended the turn too"
        );
        assert_eq!(
            said_by_the_person(&keeps),
            [("hello".to_owned(), false), ("fine".to_owned(), true)],
            "the refused input and the one behind it were not committed"
        );
        let closing = committed_of(&keeps, |payload| {
            matches!(
                payload,
                servo_agent_sdk::EventPayload::SteerRefused { .. }
                    | servo_agent_sdk::EventPayload::TurnFinished { .. }
            )
        });
        let [
            servo_agent_sdk::EventPayload::SteerRefused { turn_id: refused },
            servo_agent_sdk::EventPayload::TurnFinished {
                turn_id,
                reason,
                stopped_by,
                ..
            },
        ] = &closing[..]
        else {
            panic!("one refused steer and one ending: {closing:?}");
        };
        assert_eq!(
            refused, turn_id,
            "the surface is told the turn whose line was refused"
        );
        assert_eq!(*reason, servo_agent_sdk::TurnReason::Stopped);
        assert_eq!(
            stopped_by,
            &Some(servo_agent_sdk::StoppedBy {
                plugin: "gate".to_owned(),
                reason: "not allowed".to_owned()
            })
        );
        assert_eq!(
            session.steering().close(),
            ["after"],
            "what waited behind the refused input is still there to be queued"
        );
    }

    /// The answer is the last reply, so whether it was cut off is the last reply's
    /// to say: a reply the limit cut off is followed by another when steered input
    /// arrived, and the flag does not outlive it.
    #[tokio::test]
    async fn only_the_last_reply_of_a_steered_turn_says_whether_it_was_cut_off() {
        for (replies, cut) in [
            (
                [
                    saying("cut off", FinishReason::LENGTH),
                    saying("done", FinishReason::STOP),
                ],
                false,
            ),
            (
                [
                    saying("fine", FinishReason::STOP),
                    saying("cut off", FinishReason::LENGTH),
                ],
                true,
            ),
        ] {
            let cwd = std::env::temp_dir();
            let keeps = Keeps::default();
            let Steered { mut session, .. } = steered_at(
                &cwd,
                &keeps,
                Plays::new(replies),
                servo_agent_sdk::HookPoint::ModelRequest,
                &["keep going"],
                Vec::new(),
            );

            let turn = session
                .send("hello", &CancellationToken::new())
                .await
                .expect("the turn runs");

            assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
            assert_eq!(session.last_reply_truncated(), cut);
        }
    }

    /// A cancel that lands while a `user_message` hook runs leaves the hook
    /// unfinished, so the input is not committed as though it had: it goes back as
    /// it was typed, for the turn that follows to run through the hooks properly.
    #[tokio::test]
    async fn steered_input_whose_hook_was_cancelled_is_restored_not_committed() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        let gate = pointed(
            "gate",
            servo_agent_sdk::HookPoint::UserMessage,
            move |event: &mut servo_agent_sdk::HookEvent<'_>| {
                if let servo_agent_sdk::HookEvent::UserMessage { input } = event
                    && input.contains("steer me")
                {
                    input.push_str(" (rewritten)");
                    trigger.cancel();
                }
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        );
        let Steered { mut session, .. } = steered_at(
            &cwd,
            &keeps,
            Plays::new([saying("first", FinishReason::STOP)]),
            servo_agent_sdk::HookPoint::ModelRequest,
            &["steer me"],
            vec![gate],
        );

        let turn = session
            .send("hello", &cancel)
            .await
            .expect("an interrupted turn is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Interrupted);
        assert_eq!(said_by_the_person(&keeps), [("hello".to_owned(), false)]);
        assert_eq!(
            session.steering().close(),
            ["steer me"],
            "the words as they were typed, not as the unfinished hook left them"
        );
    }

    /// Which messages were steered in is something the log says and the transcript
    /// does not, so the context a command reads has to carry it: a caller looking for
    /// where the last turn began must not stop at one, live or after a resume.
    #[tokio::test]
    async fn a_steered_message_is_marked_in_the_context_live_and_after_a_resume() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let Steered { mut session, .. } = steered_at(
            cwd.path(),
            &keeps,
            Plays::new([
                saying("first", FinishReason::STOP),
                saying("second", FinishReason::STOP),
            ]),
            servo_agent_sdk::HookPoint::ModelRequest,
            &["use the v2 api"],
            Vec::new(),
        );
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let marks = |session: &Session| -> Vec<(&'static str, bool)> {
            session
                .context_entries()
                .into_iter()
                .map(|entry| (entry.role, entry.steered))
                .collect()
        };
        let expected = [
            ("user", false),
            ("assistant", false),
            ("user", true),
            ("assistant", false),
        ];
        assert_eq!(marks(&session), expected, "live");

        let resumed = Session::resume(
            settings(cwd.path()),
            reload_prompt("resumed"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(Keeps::default())),
            &crate::recover::StoredLog::new(committed(&keeps)),
            ResumeFindings::default(),
        );
        assert_eq!(marks(&resumed), expected, "after a resume");
    }

    /// A turn that is cancelled does not read what was steered into it: the words
    /// stay in the inbox, uncommitted, for the task that drives the session to
    /// queue as a turn of their own.
    #[tokio::test]
    async fn input_a_cancelled_turn_never_read_stays_in_the_inbox() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        // At the reply rather than the request: the hook chain does not call a
        // plugin once the turn is cancelled, so cancelling at the request would
        // stop the input being left at all.
        let canceller = pointed(
            "canceller",
            servo_agent_sdk::HookPoint::ModelResponse,
            move |_: &mut servo_agent_sdk::HookEvent<'_>| {
                trigger.cancel();
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        );
        let provider = Plays::new([saying("first", FinishReason::STOP)]);
        let Steered {
            mut session,
            answers: _,
        } = steered_at(
            &cwd,
            &keeps,
            provider,
            servo_agent_sdk::HookPoint::ModelRequest,
            &["left unread"],
            vec![canceller],
        );

        let turn = session
            .send("hello", &cancel)
            .await
            .expect("an interrupted turn is not a failure");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Interrupted);
        assert_eq!(said_by_the_person(&keeps), [("hello".to_owned(), false)]);
        assert_eq!(session.steering().close(), ["left unread"]);
    }

    /// What an edit of a message removes is what it counts: an assistant message
    /// that made a call is sized with the call's arguments and its result, and the
    /// result has no entry of its own.
    #[tokio::test]
    async fn a_message_that_made_a_call_is_sized_with_its_result_and_the_result_has_no_entry() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            running("printf 'from the command'"),
            saying("done", FinishReason::STOP),
        ]);
        let mut session = session_with(&cwd, &keeps, provider);
        session
            .send("run it", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let entries = session.context_entries();

        let roles: Vec<&str> = entries.iter().map(|entry| entry.role).collect();
        assert_eq!(roles, ["user", "assistant", "assistant"]);
        let transcript = session.messages();
        let (arguments, result) = match (&transcript[1], &transcript[2]) {
            (Message::Assistant { tool_calls, .. }, Message::Tool { content, .. }) => {
                (tool_calls[0].arguments_raw.len(), content.len())
            }
            other => panic!("a call and its result: {other:?}"),
        };
        assert_eq!(entries[0].bytes, "run it".len());
        assert_eq!(
            entries[1].bytes,
            arguments + result,
            "the call and its result"
        );
        assert_eq!(entries[2].bytes, "done".len());
    }

    /// A reply that says `text` and reports `input_tokens` for its request.
    fn saying_with_usage(text: &str, input_tokens: u64) -> Vec<super::Result<ModelDelta>> {
        vec![
            Ok(ModelDelta::Text {
                text: text.to_owned(),
            }),
            Ok(ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage {
                    input_tokens,
                    output_tokens: 1,
                    cached_tokens: None,
                    cache_write_tokens: None,
                    reasoning_tokens: None,
                },
            }),
        ]
    }

    /// A reply that reports no usage says nothing about the size of the context, so
    /// the last reading stands: `context usage` does not claim that no reply ever
    /// reported one.
    #[tokio::test]
    async fn a_reply_that_reports_no_usage_leaves_the_last_reading_in_place() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying_with_usage("one", 500), saying_with_usage("two", 0)]);
        let mut session = session_with(&cwd, &keeps, provider);
        let shared = crate::child::SharedContext::default();
        session.share_context(&shared);

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("turn");
        assert_eq!(shared.get().last_input_tokens, Some(500));

        session
            .send("second", &CancellationToken::new())
            .await
            .expect("turn");
        assert_eq!(
            shared.get().last_input_tokens,
            Some(500),
            "a reply with no usage does not erase the one before it"
        );
    }

    /// What the session publishes is readable as text by the handle a plugin holds:
    /// the user's words, the reply, the call it made and what it returned.
    #[tokio::test]
    async fn the_published_context_can_be_read_back_as_text() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            running("printf 'from the command'"),
            saying("done", FinishReason::STOP),
        ]);
        let mut session = session_with(&cwd, &keeps, provider);
        let shared = crate::child::SharedContext::default();
        session.share_context(&shared);
        session
            .send("run it", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let ids: Vec<MsgId> = shared.get().entries.into_iter().map(|e| e.id).collect();
        let text = shared.read(&ids).expect("every published id is readable");

        assert!(text.contains("run it"), "{text}");
        assert!(text.contains("called bash:"), "{text}");
        assert!(text.contains("from the command"), "{text}");
        assert!(text.contains("done"), "{text}");
    }

    /// A session started without tools offers the model none, and a call it makes
    /// anyway is answered with a refusal and never run: not offering a tool is not
    /// what keeps a command from running.
    #[tokio::test]
    async fn a_session_without_tools_offers_none_and_refuses_a_call_that_comes_anyway() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            running("printf 'it ran'"),
            saying("done", FinishReason::STOP),
        ]);
        let mut session = session_with(&cwd, &keeps, provider.clone());
        session.disable_tools();

        let turn = session
            .send("read this", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        let asked = provider.asked();
        assert!(
            asked.iter().all(|request| request.tools.is_empty()),
            "{asked:?}"
        );
        assert!(
            committed_of(&keeps, |payload: &servo_agent_sdk::EventPayload| matches!(
                payload,
                servo_agent_sdk::EventPayload::ToolStarted { .. }
            ))
            .is_empty(),
            "the command never started"
        );
        let results = committed_of(&keeps, on_result);
        let [servo_agent_sdk::EventPayload::ToolFinished { output_inline, .. }] = &results[..]
        else {
            panic!("the call is answered once: {results:?}");
        };
        assert!(
            output_inline.contains("tools are disabled"),
            "{output_inline}"
        );
        assert!(!output_inline.contains("it ran"));
    }

    /// A session that refuses its calls keeps offering the tool, so its requests
    /// carry the schema a session that runs them does (which is what lets the
    /// provider's cache serve both), and never runs what the model asks for: the
    /// call is answered in the same words a session without tools uses, and the
    /// model gets to answer in text.
    #[tokio::test]
    async fn a_session_that_refuses_its_calls_still_offers_the_tool_and_runs_none() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            running("printf 'it ran'"),
            saying("done", FinishReason::STOP),
        ]);
        let mut session = session_with(&cwd, &keeps, provider.clone());
        session.refuse_tools();

        let turn = session
            .send("read this", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        let asked = provider.asked();
        assert_eq!(
            asked.len(),
            2,
            "the model was asked again after the refusal"
        );
        assert!(
            asked
                .iter()
                .all(|request| request.tools == servo_agent_sdk::ToolDefinition::bash()),
            "{asked:?}"
        );
        assert!(
            committed_of(&keeps, |payload: &servo_agent_sdk::EventPayload| matches!(
                payload,
                servo_agent_sdk::EventPayload::ToolStarted { .. }
            ))
            .is_empty(),
            "the command never started"
        );
        let answers: Vec<String> = committed_of(&keeps, on_result)
            .into_iter()
            .filter_map(|payload| match payload {
                servo_agent_sdk::EventPayload::ToolFinished { output_inline, .. } => {
                    Some(output_inline)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            answers,
            ["tools are disabled in this session; reply in text"],
            "the call is answered once, in words the model can read"
        );
    }

    /// Reads the window a hook's context carries and writes it down.
    struct WindowProbe(Arc<Mutex<Vec<Option<u64>>>>);

    #[async_trait]
    impl servo_agent_sdk::Hook for WindowProbe {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::UserMessage
        }

        async fn call(
            &self,
            _event: &mut servo_agent_sdk::HookEvent<'_>,
            ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            self.0.lock().unwrap().push(ctx.context_window());
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    /// Resolves any model to one with a window of 300 tokens, served by `Plays`.
    #[derive(Debug)]
    struct WindowModels(Arc<Plays>);

    impl super::Providers for WindowModels {
        fn resolve(&self, spec: &str) -> super::Result<super::ResolvedProvider> {
            let (provider, model) = spec.split_once('/').expect("provider/model");
            Ok((
                Arc::clone(&self.0) as Arc<dyn Provider>,
                super::ModelChoice {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                    api: "chat_completions".to_owned(),
                },
                crate::config::ReasoningProfile {
                    context_window: Some(300),
                    ..Default::default()
                },
            ))
        }
    }

    /// A hook reads the window of the model the session asks now: the one it
    /// started on, then the one it switched to, and nothing when none is stated.
    #[tokio::test]
    async fn a_hook_reads_the_window_of_the_model_the_session_asks_now() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let provider = Plays::new([saying("one", FinishReason::STOP)]);
        let switched = Plays::new([saying("two", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.hooks = vec![servo_agent_sdk::RegisteredHook::new(
            "probe",
            Arc::new(WindowProbe(Arc::clone(&seen))),
        )];
        set.reasoning.context_window = Some(100);
        set.providers = Some(Arc::new(WindowModels(switched)));
        let mut session = session_with_settings(&cwd, &keeps, set, provider);

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("turn");
        session.set_model("beta/b").await.expect("a switch");
        session
            .send("second", &CancellationToken::new())
            .await
            .expect("turn");

        assert_eq!(*seen.lock().unwrap(), [Some(100), Some(300)]);
    }

    /// Reads the plugin directory a hook's context names and writes it down.
    struct DirProbe(Arc<Mutex<Vec<Option<std::path::PathBuf>>>>);

    #[async_trait]
    impl servo_agent_sdk::Hook for DirProbe {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::UserMessage
        }

        async fn call(
            &self,
            _event: &mut servo_agent_sdk::HookEvent<'_>,
            ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            self.0.lock().unwrap().push(ctx.plugin_dir());
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    /// A hook is told where its plugin keeps this session's state when the
    /// session has a directory, and is told nothing when it has none.
    #[tokio::test]
    async fn a_hook_reads_where_its_plugin_keeps_the_sessions_state() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut set = settings(&cwd);
        set.hooks = vec![servo_agent_sdk::RegisteredHook::new(
            "probe",
            Arc::new(DirProbe(Arc::clone(&seen))),
        )];
        set.session_dir = Some(std::path::PathBuf::from("/s/sessions/sess_1"));
        let provider = Plays::new([saying("one", FinishReason::STOP)]);
        let mut session = session_with_settings(&cwd, &keeps, set, provider);
        session
            .send("first", &CancellationToken::new())
            .await
            .expect("turn");

        let keeps = Keeps::default();
        let mut bare = settings(&cwd);
        bare.hooks = vec![servo_agent_sdk::RegisteredHook::new(
            "probe",
            Arc::new(DirProbe(Arc::clone(&seen))),
        )];
        let provider = Plays::new([saying("one", FinishReason::STOP)]);
        let mut session = session_with_settings(&cwd, &keeps, bare, provider);
        session
            .send("first", &CancellationToken::new())
            .await
            .expect("turn");

        assert_eq!(
            *seen.lock().unwrap(),
            [
                Some(std::path::PathBuf::from("/s/sessions/sess_1/plugins/probe")),
                None
            ]
        );
    }

    /// Reads the model a hook's context carries and writes it down.
    struct ModelProbe(Arc<Mutex<Vec<Option<servo_agent_sdk::ModelRef>>>>);

    #[async_trait]
    impl servo_agent_sdk::Hook for ModelProbe {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::UserMessage
        }

        async fn call(
            &self,
            _event: &mut servo_agent_sdk::HookEvent<'_>,
            ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            self.0.lock().unwrap().push(ctx.model());
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    /// A hook reads the provider and model the session asks now: the ones it
    /// started on, then the ones it switched to.
    #[tokio::test]
    async fn a_hook_reads_the_provider_and_model_the_session_asks_now() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let provider = Plays::new([saying("one", FinishReason::STOP)]);
        let switched = Plays::new([saying("two", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.hooks = vec![servo_agent_sdk::RegisteredHook::new(
            "probe",
            Arc::new(ModelProbe(Arc::clone(&seen))),
        )];
        set.providers = Some(Arc::new(WindowModels(switched)));
        let mut session = session_with_settings(&cwd, &keeps, set, provider);

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("turn");
        session.set_model("beta/b").await.expect("a switch");
        session
            .send("second", &CancellationToken::new())
            .await
            .expect("turn");

        let model = |provider: &str, model: &str| {
            Some(servo_agent_sdk::ModelRef {
                provider: provider.to_owned(),
                model: model.to_owned(),
            })
        };
        assert_eq!(
            *seen.lock().unwrap(),
            [model("test", "test"), model("beta", "b")]
        );
    }

    /// Writes down what a hook's context makes of a piece of text a plugin keeps.
    struct ScrubProbe(Arc<Mutex<Vec<String>>>);

    #[async_trait]
    impl servo_agent_sdk::Hook for ScrubProbe {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::UserMessage
        }

        async fn call(
            &self,
            _event: &mut servo_agent_sdk::HookEvent<'_>,
            ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            self.0
                .lock()
                .unwrap()
                .push(ctx.redact("keep session-secret and configured-key"));
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    /// A hook scrubs what it keeps the way the session scrubs what it records: not
    /// at all before the host installs a boundary, and through it after.
    #[tokio::test]
    async fn a_hook_scrubs_through_the_sessions_redaction_boundary() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut set = settings(&cwd);
        set.hooks = vec![servo_agent_sdk::RegisteredHook::new(
            "probe",
            Arc::new(ScrubProbe(Arc::clone(&seen))),
        )];
        let provider = Plays::new([
            saying("one", FinishReason::STOP),
            saying("two", FinishReason::STOP),
        ]);
        let mut session = session_with_settings(&cwd, &keeps, set, provider);
        session
            .send("first", &CancellationToken::new())
            .await
            .expect("turn");
        session.set_redaction(test_redaction().with_seeds(["configured-key"]));
        session
            .send("second", &CancellationToken::new())
            .await
            .expect("turn");

        assert_eq!(
            *seen.lock().unwrap(),
            [
                "keep session-secret and configured-key",
                "keep [redacted] and [redacted]",
            ]
        );
    }

    /// A reload replaces the boundary the session records with, and a hook scrubs
    /// through the new one: its configured values and the ones the session already
    /// knew.
    #[tokio::test]
    async fn a_hook_scrubs_through_the_boundary_a_reload_installed() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let (mut session, _) = knowing_a_key(cwd.path(), "after");
        let ctx = session.hooks.state().ctx(
            &servo_agent_sdk::SessionId::from("sess_1"),
            cwd.path(),
            "probe",
        );
        assert_eq!(
            ctx.redact("resolved-key configured-key"),
            "[redacted] configured-key"
        );

        session.reload().await.expect("the reload succeeds");

        assert_eq!(
            ctx.redact("resolved-key configured-key"),
            "[redacted] [redacted]"
        );
    }

    /// A hook that faults is recorded where the session was told to share its
    /// faults, which is what lets a handle built before the session answer for it.
    #[tokio::test]
    async fn a_plugin_whose_hook_faults_is_off_in_the_faults_the_session_shares() {
        struct Fails;

        #[async_trait]
        impl servo_agent_sdk::Hook for Fails {
            fn point(&self) -> servo_agent_sdk::HookPoint {
                servo_agent_sdk::HookPoint::UserMessage
            }

            async fn call(
                &self,
                _event: &mut servo_agent_sdk::HookEvent<'_>,
                _ctx: &servo_agent_sdk::SessionCtx,
            ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
                Err(servo_agent_sdk::Error::Invalid("no".to_owned()))
            }
        }
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut set = settings(&cwd);
        set.hooks = vec![servo_agent_sdk::RegisteredHook::new(
            "shaky",
            Arc::new(Fails),
        )];
        let provider = Plays::new([saying("one", FinishReason::STOP)]);
        let mut session = session_with_settings(&cwd, &keeps, set, provider);
        let shared = crate::HookFaults::default();
        session.share_faults(&shared);
        assert!(!shared.is_off("shaky"));

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("turn");

        assert!(shared.is_off("shaky"));
        assert!(
            session.faults().is_off("shaky"),
            "the session reads what it wrote"
        );
    }

    /// A host whose summarizer role is one scripted provider.
    #[derive(Debug)]
    struct Summarizing(Arc<Plays>);

    impl super::Providers for Summarizing {
        fn resolve(&self, _spec: &str) -> super::Result<super::ResolvedProvider> {
            Err(servo_agent_sdk::Error::Invalid(
                "only the summarizer is asked".to_owned(),
            ))
        }

        fn resolve_summarizer(&self) -> super::Result<super::ResolvedProvider> {
            Ok((
                Arc::clone(&self.0) as Arc<dyn Provider>,
                super::ModelChoice {
                    provider: "test".to_owned(),
                    model: "small".to_owned(),
                    api: "chat_completions".to_owned(),
                },
                crate::config::ReasoningProfile::default(),
            ))
        }
    }

    /// The generated names the log holds, in order.
    fn generated(keeps: &Keeps) -> Vec<String> {
        keeps
            .events()
            .into_iter()
            .filter_map(|event| match event.payload {
                servo_agent_sdk::EventPayload::SessionRenamed {
                    title,
                    generated: true,
                } => Some(title),
                _ => None,
            })
            .collect()
    }

    /// The title request runs beside the turn, so a test waits for it to land.
    async fn until_titled(keeps: &Keeps) {
        for _ in 0..200 {
            if !generated(keeps).is_empty() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("no title was committed: {:?}", keeps.events());
    }

    /// The first message goes to the summarizer, whose few words become the title
    /// in the log, and the main model is never shown the request for it.
    #[tokio::test]
    async fn the_first_message_is_titled_by_the_summarizer() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let main = Plays::new([saying("the answer", FinishReason::STOP)]);
        let summarizer = Plays::new([saying("Parser rewrite", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
        let mut session = session_with_settings(&cwd, &keeps, set, main.clone());
        session.set_auto_title(true);

        session
            .send("rewrite the parser to be lazy", &CancellationToken::new())
            .await
            .expect("a turn");
        until_titled(&keeps).await;

        assert_eq!(generated(&keeps), vec!["Parser rewrite".to_owned()]);
        let asked = summarizer.asked();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].system_prompt, crate::titler::SYSTEM_PROMPT);
        assert!(asked[0].tools.is_empty());
        assert_eq!(
            main.asked().len(),
            1,
            "the turn is asked once, by its own model"
        );
        assert!(
            !main.asked()[0]
                .system_prompt
                .contains("You write short titles"),
            "the main model is not the title's"
        );
    }

    /// Only the first message of a session is sent: the second is part of a
    /// conversation that already has its name.
    #[tokio::test]
    async fn only_the_first_message_is_titled() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let main = Plays::new([
            saying("one", FinishReason::STOP),
            saying("two", FinishReason::STOP),
        ]);
        let summarizer = Plays::new([
            saying("First title", FinishReason::STOP),
            saying("Second title", FinishReason::STOP),
        ]);
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
        let mut session = session_with_settings(&cwd, &keeps, set, main);
        session.set_auto_title(true);

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("a turn");
        until_titled(&keeps).await;
        session
            .send("second", &CancellationToken::new())
            .await
            .expect("a turn");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        assert_eq!(generated(&keeps), vec!["First title".to_owned()]);
        assert_eq!(summarizer.asked().len(), 1);
    }

    /// Without the setting, no request is made and nothing is recorded.
    #[tokio::test]
    async fn a_session_that_is_not_asked_to_title_makes_no_request() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let summarizer = Plays::new([saying("A title", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
        let mut session = session_with_settings(
            &cwd,
            &keeps,
            set,
            Plays::new([saying("one", FinishReason::STOP)]),
        );

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("a turn");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        assert!(generated(&keeps).is_empty());
        assert!(summarizer.asked().is_empty());
    }

    /// A session a plugin started is not one a person will look for in a list.
    #[tokio::test]
    async fn a_child_session_is_not_titled() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let summarizer = Plays::new([saying("A title", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.depth = 1;
        set.parent_id = Some("sess_parent".into());
        set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
        let mut session = session_with_settings(
            &cwd,
            &keeps,
            set,
            Plays::new([saying("one", FinishReason::STOP)]),
        );
        session.set_auto_title(true);

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("a turn");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        assert!(summarizer.asked().is_empty());
    }

    /// A summarizer that fails costs the session nothing: the turn is answered
    /// and no record of the failure is made.
    #[tokio::test]
    async fn a_summarizer_that_fails_leaves_the_session_untitled_and_the_turn_whole() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let summarizer = Plays::new([vec![Err(servo_agent_sdk::Error::Other(
            "the endpoint is down".to_owned(),
        ))]]);
        let mut set = settings(&cwd);
        set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
        let mut session = session_with_settings(
            &cwd,
            &keeps,
            set,
            Plays::new([saying("the answer", FinishReason::STOP)]),
        );
        session.set_auto_title(true);

        let turn = session
            .send("first", &CancellationToken::new())
            .await
            .expect("a turn");
        for _ in 0..100 {
            if !summarizer.asked().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        assert!(generated(&keeps).is_empty());
        assert!(
            keeps.events().iter().all(|event| !matches!(
                event.payload,
                servo_agent_sdk::EventPayload::Warning { .. }
            )),
            "a title is not worth a warning"
        );
    }

    /// A host with no summarizer role never titles, and says nothing.
    #[tokio::test]
    async fn a_host_with_no_summarizer_never_titles() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let mut session = session_with_settings(
            &cwd,
            &keeps,
            settings(&cwd),
            Plays::new([saying("one", FinishReason::STOP)]),
        );
        session.set_auto_title(true);

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("a turn");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert!(generated(&keeps).is_empty());
    }

    /// A session that states no window reports none, rather than a default a
    /// hook would then divide by.
    #[tokio::test]
    async fn a_hook_is_told_when_the_model_has_no_stated_window() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let provider = Plays::new([saying("one", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.hooks = vec![servo_agent_sdk::RegisteredHook::new(
            "probe",
            Arc::new(WindowProbe(Arc::clone(&seen))),
        )];
        let mut session = session_with_settings(&cwd, &keeps, set, provider);

        session
            .send("first", &CancellationToken::new())
            .await
            .expect("turn");

        assert_eq!(*seen.lock().unwrap(), [None]);
    }

    /// Reads the handle and the warning channel a hook's context carries.
    struct HandleProbe(Arc<Mutex<Vec<Option<String>>>>);

    #[async_trait]
    impl servo_agent_sdk::Hook for HandleProbe {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::UserMessage
        }

        async fn call(
            &self,
            _event: &mut servo_agent_sdk::HookEvent<'_>,
            ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            self.0
                .lock()
                .unwrap()
                .push(ctx.session().map(|session| session.id().to_string()));
            ctx.warn("the window is unknown");
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    struct NoChildren;

    #[async_trait]
    impl crate::child::ChildHost for NoChildren {
        async fn build(
            self: Arc<Self>,
            _request: crate::child::ChildRequest<'_>,
        ) -> servo_agent_sdk::Result<Session> {
            Err(servo_agent_sdk::Error::Other("no child here".to_owned()))
        }
    }

    /// A hook is handed the session's own handle once the host installs one, and
    /// what it warns about reaches the log as a warning tagged with its plugin.
    #[tokio::test]
    async fn a_hook_is_handed_the_session_handle_and_can_warn_through_the_log() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let provider = Plays::new([
            saying("one", FinishReason::STOP),
            saying("two", FinishReason::STOP),
        ]);
        let mut set = settings(&cwd);
        set.hooks = vec![servo_agent_sdk::RegisteredHook::new(
            "probe",
            Arc::new(HandleProbe(Arc::clone(&seen))),
        )];
        let mut session = session_with_settings(&cwd, &keeps, set, provider);

        session
            .send("before", &CancellationToken::new())
            .await
            .expect("turn");
        session.set_session_handle(crate::child::CurrentSession::handle(
            crate::child::Hosting::new("sess_1".into(), 0, &cwd),
            Arc::new(NoChildren),
            session.emitter().clone(),
            crate::child::Children::new(),
        ));
        session
            .send("after", &CancellationToken::new())
            .await
            .expect("turn");

        assert_eq!(*seen.lock().unwrap(), [None, Some("sess_1".to_owned())]);
        let warnings: Vec<_> = committed_of(
            &keeps,
            |payload: &servo_agent_sdk::EventPayload| matches!(payload, servo_agent_sdk::EventPayload::Warning { code, .. } if code == "probe"),
        );
        assert_eq!(warnings.len(), 2, "one per call: {warnings:?}");
    }
    #[tokio::test]
    async fn cancellation_during_first_turn_does_not_skip_startup_hooks() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut hooks = Vec::new();
        for (index, point) in [
            servo_agent_sdk::HookPoint::Headless,
            servo_agent_sdk::HookPoint::InstructionsLoaded,
            servo_agent_sdk::HookPoint::SessionStart,
        ]
        .into_iter()
        .enumerate()
        {
            configured_into(
                &mut hooks,
                &seen,
                &format!("command#{index}"),
                point,
                |_| servo_agent_sdk::HookOutcome::Continue,
            );
        }
        let mut session = configured_session(
            &cwd,
            &keeps,
            Plays::new([saying("never", FinishReason::STOP)]),
            hooks,
            instructed_prompt(),
            asks(false, servo_agent_sdk::ApprovalPolicy::Never),
        );
        let cancel = CancellationToken::new();
        cancel.cancel();
        let turn = session
            .send("hello", &cancel)
            .await
            .expect("the turn finishes");
        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Interrupted);
        let startup = take_seen(&seen);
        assert_eq!(
            points(&startup),
            [
                servo_agent_sdk::HookPoint::Headless,
                servo_agent_sdk::HookPoint::InstructionsLoaded,
                servo_agent_sdk::HookPoint::SessionStart,
            ],
            "a cancelled first turn still announces the session"
        );
    }

    #[tokio::test]
    async fn configured_lifecycle_hooks_report_startup_reload_and_end() {
        let cwd = tempfile::tempdir().expect("temp dir");
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut hooks = Vec::new();
        for (index, point) in [
            servo_agent_sdk::HookPoint::Headless,
            servo_agent_sdk::HookPoint::InstructionsLoaded,
            servo_agent_sdk::HookPoint::SessionStart,
            servo_agent_sdk::HookPoint::SessionEnd,
        ]
        .into_iter()
        .enumerate()
        {
            configured_into(
                &mut hooks,
                &seen,
                &format!("command#{index}"),
                point,
                |_| servo_agent_sdk::HookOutcome::Continue,
            );
        }
        let mut session = configured_session(
            cwd.path(),
            &keeps,
            Arc::new(UnusedProvider),
            hooks.clone(),
            instructed_prompt(),
            asks(false, servo_agent_sdk::ApprovalPolicy::Never),
        );
        let next_hooks = hooks.clone();
        let cwd_for_reload = cwd.path().to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&cwd_for_reload, instructed_prompt());
            fresh.hooks = next_hooks.clone();
            Ok(fresh)
        })));

        session.announce_start().await;

        let startup = take_seen(&seen);
        assert_eq!(
            points(&startup),
            [
                servo_agent_sdk::HookPoint::Headless,
                servo_agent_sdk::HookPoint::InstructionsLoaded,
                servo_agent_sdk::HookPoint::SessionStart,
            ],
            "headless, then each instruction file, then session_start"
        );
        assert_eq!(startup[0].approval_policy.as_deref(), Some("never"));
        assert_eq!(startup[0].depth, Some(0));
        assert_eq!(startup[1].trigger.as_deref(), Some("startup"));
        assert_eq!(startup[1].path.as_deref(), Some("AGENTS.md"));
        assert_eq!(startup[1].contribution.as_deref(), Some("instructions"));
        assert_eq!(startup[1].kind.as_deref(), Some("context_file"));
        assert_eq!(startup[1].bytes, Some(5_000));
        assert_eq!(startup[1].truncated, Some(true));
        assert_eq!(startup[2].source.as_deref(), Some("startup"));
        for payload in &startup {
            assert_eq!(payload.session_id.as_deref(), Some("sess_1"));
            assert_eq!(payload.cwd.as_deref(), Some(cwd.path().to_str().unwrap()));
        }
        assert!(
            startup
                .iter()
                .all(|payload| payload.point != servo_agent_sdk::HookPoint::SessionEnd)
        );

        session.announce_start().await;
        assert!(take_seen(&seen).is_empty(), "the start pair is spent once");

        session.reload().await.expect("the reload succeeds");
        let reloaded = take_seen(&seen);
        assert_eq!(
            points(&reloaded),
            [
                servo_agent_sdk::HookPoint::InstructionsLoaded,
                servo_agent_sdk::HookPoint::SessionStart,
            ],
            "a reload never tells configured handlers the session ended"
        );
        assert_eq!(reloaded[0].trigger.as_deref(), Some("reload"));
        assert_eq!(reloaded[1].source.as_deref(), Some("reload"));

        session
            .end(EndReason::Completed)
            .await
            .expect("the session ends");
        let ended = take_seen(&seen);
        assert_eq!(points(&ended), [servo_agent_sdk::HookPoint::SessionEnd]);
        assert_eq!(ended[0].reason.as_deref(), Some("completed"));

        session
            .end(EndReason::Completed)
            .await
            .expect("ending again is harmless");
        assert!(take_seen(&seen).is_empty(), "session_end runs once");
    }

    #[tokio::test]
    async fn configured_headless_and_end_stay_silent_when_a_person_is_asked_or_nothing_started() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let (headless, heard_headless) =
            configured("command#0", servo_agent_sdk::HookPoint::Headless, |_| {
                servo_agent_sdk::HookOutcome::Continue
            });
        let (end, heard_end) =
            configured("command#1", servo_agent_sdk::HookPoint::SessionEnd, |_| {
                servo_agent_sdk::HookOutcome::Continue
            });
        let mut session = configured_session(
            &cwd,
            &keeps,
            Arc::new(UnusedProvider),
            vec![headless, end],
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Always),
        );

        session
            .end(EndReason::Completed)
            .await
            .expect("ending an unannounced session does nothing");
        assert!(
            take_seen(&heard_end).is_empty(),
            "nothing started, nothing ends"
        );

        session.announce_start().await;
        assert!(
            take_seen(&heard_headless).is_empty(),
            "a person is asked, so the session is not headless"
        );

        session
            .end(EndReason::Interrupted)
            .await
            .expect("the session ends");
        let ended = take_seen(&heard_end);
        assert_eq!(points(&ended), [servo_agent_sdk::HookPoint::SessionEnd]);
        assert_eq!(ended[0].reason.as_deref(), Some("interrupted"));
    }

    #[tokio::test]
    async fn configured_turn_end_reports_completed_stopped_and_error_once() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let (end, completed) = configured("command#0", servo_agent_sdk::HookPoint::TurnEnd, |_| {
            servo_agent_sdk::HookOutcome::Continue
        });
        let mut session = configured_session(
            &cwd,
            &keeps,
            Plays::new([saying("done", FinishReason::STOP)]),
            vec![end],
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Never),
        );
        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");
        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Completed);
        let seen = take_seen(&completed);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].reason.as_deref(), Some("completed"));
        assert!(seen[0].turn_id.is_some());
        assert_eq!(seen[0].stopped_by, None);

        let keeps = Keeps::default();
        let (end, stopped) = configured("command#1", servo_agent_sdk::HookPoint::TurnEnd, |_| {
            servo_agent_sdk::HookOutcome::Continue
        });
        let gate = pointed("curfew", servo_agent_sdk::HookPoint::TurnStart, |_| {
            Ok(servo_agent_sdk::HookOutcome::Stop {
                reason: "quiet hours".to_owned(),
            })
        });
        let mut session = configured_session(
            &cwd,
            &keeps,
            Plays::new([saying("never", FinishReason::STOP)]),
            vec![end, gate],
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Never),
        );
        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");
        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Stopped);
        let seen = take_seen(&stopped);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].reason.as_deref(), Some("stopped"));
        assert_eq!(
            seen[0].stopped_by,
            Some(serde_json::json!({"plugin": "curfew", "reason": "quiet hours"}))
        );

        let keeps = Keeps::default();
        let (end, errored) = configured("command#2", servo_agent_sdk::HookPoint::TurnEnd, |_| {
            servo_agent_sdk::HookOutcome::Continue
        });
        let mut session = configured_session(
            &cwd,
            &keeps,
            Arc::new(FallsOver),
            vec![end],
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Never),
        );
        let cancel = CancellationToken::new();
        let unwound = {
            let sending = session.send("hello", &cancel);
            futures::pin_mut!(sending);
            futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
        };
        assert!(unwound.is_err(), "the provider panicked");
        session.abandon_turn().await;
        let seen = take_seen(&errored);
        assert_eq!(seen.len(), 1, "the abandoned turn ends once");
        assert_eq!(seen[0].reason.as_deref(), Some("error"));
        assert_eq!(seen[0].stopped_by, None);
    }

    #[tokio::test]
    async fn configured_interrupt_runs_once_before_turn_end_and_names_its_source() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut hooks = Vec::new();
        configured_into(
            &mut hooks,
            &seen,
            "command#0",
            servo_agent_sdk::HookPoint::Interrupt,
            |_| servo_agent_sdk::HookOutcome::Continue,
        );
        configured_into(
            &mut hooks,
            &seen,
            "command#1",
            servo_agent_sdk::HookPoint::TurnEnd,
            |_| servo_agent_sdk::HookOutcome::Continue,
        );
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        let canceller = pointed(
            "canceller",
            servo_agent_sdk::HookPoint::ModelResponse,
            move |_| {
                trigger.cancel();
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        );
        let mut all = hooks.clone();
        all.push(canceller);
        let mut session = configured_session(
            &cwd,
            &keeps,
            Plays::new([saying("thought", FinishReason::STOP)]),
            all,
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Never),
        );
        let turn = session
            .send("think", &cancel)
            .await
            .expect("an interrupted turn is not a failure");
        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Interrupted);
        let first = take_seen(&seen);
        assert_eq!(
            points(&first),
            [
                servo_agent_sdk::HookPoint::Interrupt,
                servo_agent_sdk::HookPoint::TurnEnd,
            ],
            "interrupt before turn_end"
        );
        assert_eq!(first[0].source.as_deref(), Some("turn"));
        assert_eq!(first[1].reason.as_deref(), Some("interrupted"));
        assert_eq!(first[0].turn_id, first[1].turn_id);
        assert_eq!(first[1].stopped_by, None);

        let keeps = Keeps::default();
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        let canceller = pointed(
            "canceller",
            servo_agent_sdk::HookPoint::ModelResponse,
            move |_| {
                trigger.cancel();
                Ok(servo_agent_sdk::HookOutcome::Continue)
            },
        );
        let mut all = hooks;
        all.push(canceller);
        let mut session = configured_session(
            &cwd,
            &keeps,
            Plays::new([saying("thought", FinishReason::STOP)]),
            all,
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Never),
        );
        session
            .cancel_source()
            .store(2, std::sync::atomic::Ordering::Relaxed);
        let turn = session
            .send("think", &cancel)
            .await
            .expect("an interrupted turn is not a failure");
        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Interrupted);
        let second = take_seen(&seen);
        assert_eq!(second[0].point, servo_agent_sdk::HookPoint::Interrupt);
        assert_eq!(second[0].source.as_deref(), Some("session_end"));
    }

    #[tokio::test]
    async fn configured_user_message_blockers_refuse_plain_and_steered_input() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let (message, heard) = configured(
            "command#0",
            servo_agent_sdk::HookPoint::UserMessage,
            |payload| {
                if payload.prompt.as_deref() == Some("block me") {
                    servo_agent_sdk::HookOutcome::Block {
                        reason: "not this".to_owned(),
                    }
                } else {
                    servo_agent_sdk::HookOutcome::Continue
                }
            },
        );
        let mut session = configured_session(
            &cwd,
            &keeps,
            Plays::new([saying("never asked", FinishReason::STOP)]),
            vec![message.clone()],
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Never),
        );
        let turn = session
            .send("block me", &CancellationToken::new())
            .await
            .expect("a blocked turn is not a failure");
        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Stopped);
        assert_eq!(
            turn.stopped_by, None,
            "a block does not name a plugin on the turn"
        );
        let seen = take_seen(&heard);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].prompt.as_deref(), Some("block me"));
        assert_eq!(seen[0].source.as_deref(), Some("user"));
        assert!(
            committed_of(&keeps, on_input).is_empty(),
            "a blocked input is never committed"
        );
        let warnings = committed_of(&keeps, on_warning);
        assert!(
            matches!(
                warnings.as_slice(),
                [servo_agent_sdk::EventPayload::Warning { code, message }]
                    if code == "user_message_blocked" && message.contains("not this")
            ),
            "the block reason is shown without naming a plugin on the turn: {warnings:?}"
        );
        assert_eq!(committed_of(&keeps, on_closing).len(), 1);

        let keeps = Keeps::default();
        let provider = Plays::new([
            saying("first", FinishReason::STOP),
            saying("second", FinishReason::STOP),
        ]);
        let Steered { mut session, .. } = steered_at(
            &cwd,
            &keeps,
            provider,
            servo_agent_sdk::HookPoint::ModelRequest,
            &["block me"],
            vec![message],
        );
        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("a blocked steered input is not a failure");
        assert_eq!(turn.reason, servo_agent_sdk::TurnReason::Stopped);
        let seen = take_seen(&heard);
        let steered: Vec<_> = seen
            .iter()
            .filter(|payload| payload.source.as_deref() == Some("steered"))
            .collect();
        assert_eq!(steered.len(), 1);
        assert_eq!(steered[0].prompt.as_deref(), Some("block me"));
        assert_eq!(said_by_the_person(&keeps), [("hello".to_owned(), false)]);
        let warnings = committed_of(&keeps, on_warning);
        assert!(
            matches!(
                warnings.as_slice(),
                [servo_agent_sdk::EventPayload::Warning { code, message }]
                    if code == "user_message_blocked" && message.contains("not this")
            ),
            "a refused steer carries its reason too: {warnings:?}"
        );
        let closing = committed_of(&keeps, |payload| {
            matches!(
                payload,
                servo_agent_sdk::EventPayload::SteerRefused { .. }
                    | servo_agent_sdk::EventPayload::TurnFinished { .. }
            )
        });
        let [
            servo_agent_sdk::EventPayload::SteerRefused { turn_id: refused },
            servo_agent_sdk::EventPayload::TurnFinished { turn_id, .. },
        ] = &closing[..]
        else {
            panic!("one refused steer and one ending: {closing:?}");
        };
        assert_eq!(
            refused, turn_id,
            "the surface is told the turn whose line was refused"
        );
        assert!(
            session.steering().close().is_empty(),
            "the refused input is not queued as a turn of its own"
        );
    }

    #[tokio::test]
    async fn configured_tool_hooks_see_the_call_and_final_output_and_can_block() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut hooks = Vec::new();
        configured_into(
            &mut hooks,
            &seen,
            "command#0",
            servo_agent_sdk::HookPoint::ToolBefore,
            |_| servo_agent_sdk::HookOutcome::Continue,
        );
        configured_into(
            &mut hooks,
            &seen,
            "command#1",
            servo_agent_sdk::HookPoint::ToolAfter,
            |_| servo_agent_sdk::HookOutcome::Continue,
        );
        let provider = Plays::new([
            running("printf 'the whole output'"),
            saying("done", FinishReason::STOP),
        ]);
        let mut session = configured_session(
            &cwd,
            &keeps,
            provider,
            hooks,
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Never),
        );
        session
            .send("run it", &CancellationToken::new())
            .await
            .expect("the turn runs");
        let seen = take_seen(&seen);
        assert_eq!(
            points(&seen),
            [
                servo_agent_sdk::HookPoint::ToolBefore,
                servo_agent_sdk::HookPoint::ToolAfter,
            ]
        );
        assert_eq!(seen[0].call_id.as_deref(), Some("call_1"));
        assert_eq!(seen[0].tool_name.as_deref(), Some("bash"));
        assert_eq!(
            seen[0]
                .tool_input
                .as_ref()
                .and_then(|input| input.get("command")),
            Some(&serde_json::json!("printf 'the whole output'"))
        );
        assert_eq!(seen[1].call_id.as_deref(), Some("call_1"));
        assert_eq!(seen[1].exit_code, Some(0));
        assert_eq!(seen[1].timed_out, Some(false));
        assert_eq!(seen[1].truncated, Some(false));
        assert_eq!(seen[1].output_path, None);
        let output = seen[1].tool_output.as_ref().expect("final output");
        assert_eq!(output["text"], "the whole output");
        assert_eq!(output["binary"], false);
        assert!(output["output_bytes"].as_u64().expect("bytes") > 0);
        assert_eq!(output["output_lines"], 1);

        let keeps = Keeps::default();
        let (before, blocked) = configured(
            "command#2",
            servo_agent_sdk::HookPoint::ToolBefore,
            |payload| {
                if payload
                    .tool_input
                    .as_ref()
                    .and_then(|input| input.get("command"))
                    .and_then(|command| command.as_str())
                    == Some("printf 'never runs'")
                {
                    servo_agent_sdk::HookOutcome::Block {
                        reason: "blocked by handler".to_owned(),
                    }
                } else {
                    servo_agent_sdk::HookOutcome::Continue
                }
            },
        );
        let provider = Plays::new([
            running("printf 'never runs'"),
            saying("understood", FinishReason::STOP),
        ]);
        let mut session = configured_session(
            &cwd,
            &keeps,
            provider.clone(),
            vec![before],
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Never),
        );
        session
            .send("run it", &CancellationToken::new())
            .await
            .expect("a blocked call is not a failed turn");
        let seen = take_seen(&blocked);
        assert_eq!(points(&seen), [servo_agent_sdk::HookPoint::ToolBefore]);
        let vetoed = committed_of(&keeps, on_veto);
        let [
            servo_agent_sdk::EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
            },
        ] = &vetoed[..]
        else {
            panic!("one refusal: {vetoed:?}");
        };
        assert_eq!(call_id, &CallId::from("call_1"));
        assert_eq!(plugin, "command#2");
        assert_eq!(reason, "blocked by handler");
        assert!(
            committed(&keeps).iter().all(|event| !matches!(
                event.payload,
                servo_agent_sdk::EventPayload::ToolStarted { .. }
            )),
            "nothing ran"
        );
        let asked = provider.asked();
        assert!(
            results_in(asked.last().expect("a second request"))
                .iter()
                .any(|result| result.contains("denied by command#2: blocked by handler"))
        );
    }

    #[tokio::test]
    async fn a_configured_tool_before_allow_does_not_skip_the_call() {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let (before, seen) =
            configured("command#9", servo_agent_sdk::HookPoint::ToolBefore, |_| {
                servo_agent_sdk::HookOutcome::Allow {
                    reason: "let it run".to_owned(),
                }
            });
        let provider = Plays::new([running("printf 'ran'"), saying("done", FinishReason::STOP)]);
        let mut session = configured_session(
            &cwd,
            &keeps,
            provider,
            vec![before],
            instructed_prompt(),
            asks(true, servo_agent_sdk::ApprovalPolicy::Never),
        );
        session
            .send("run it", &CancellationToken::new())
            .await
            .expect("the turn runs");
        assert_eq!(
            take_seen(&seen).len(),
            1,
            "the configured handler was asked"
        );
        assert_eq!(
            committed_of(&keeps, on_result).len(),
            1,
            "allow at tool_before is ignored, so the call ran"
        );
    }
}
