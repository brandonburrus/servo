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
    Error, IdentityContextPolicy, ModelRequestInput, ModelResponseInput, NetworkPolicy,
    PromptAdornment, Provider, Reaped, RegisteredCommand, RegisteredHook, ReloadReport, Result,
    SandboxPosture, SessionEndInput, SessionStartInput, ToolAfterInput, ToolBeforeInput,
    TurnStartInput, UserMessageInput,
};
use servo_agent_sdk::{
    AssistantBlock, BASH_TOOL_NAME, BashArgs, BlobRef, CallId, ContentPart, EventPayload,
    FinishReason, HookPoint, Message, ModelDelta, ModelReply, ModelRequest, MsgId, PluginRef,
    ProviderOpaque, ReapOutcome, ReasoningEffort, ReasoningInfo, ReqId, SessionId, SessionInfo,
    Sha256Hex, StoppedBy, ToolCall, ToolCallDelta, ToolDefinition, TurnId, TurnReason, Usage,
    WakeTrigger,
};
use tokio_util::sync::CancellationToken;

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
use crate::prompt::Prompt;
use crate::retry::{RetryPolicy, attempt_with_retry, error_kind};
use crate::shell::{CallClocks, Outcome, OutputTap, Shell, ShellCall, Stop};
use crate::steer::Steering;

/// The version of the `events.jsonl` shape this core writes.
pub const SCHEMA_VERSION: u32 = servo_agent_sdk::EVENT_SCHEMA_VERSION;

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

/// Told when the running turn has recorded its start.
type TurnStartedHook = Box<dyn FnOnce(Result<()>) + Send>;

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
    pub slash_commands: Vec<Arc<servo_agent_sdk::SlashCommandEntry>>,
    /// Rebuilt prompt adornments for the active surface.
    pub prompt_adornments: Vec<Arc<dyn PromptAdornment>>,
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
    /// The usage the last reply reported, for hooks that need more than its input count.
    last_usage: Option<servo_agent_sdk::Usage>,
    /// Whether the model is offered no tool. See [`Session::disable_tools`].
    tools_disabled: bool,
    /// Whether every call the model makes is refused. See [`Session::refuse_tools`].
    tools_refused: bool,
    /// Whether the last reply ended at the output token limit, which a caller
    /// waiting for the whole answer needs to know.
    last_reply_truncated: bool,
    /// The user messages that were steered into a turn rather than opening one,
    /// which the log says and the transcript does not.
    steered: BTreeSet<MsgId>,
    /// Told once the running turn's start is in the log, or with why it could
    /// not be. A driver installs it before a turn so the send that opens it is
    /// answered only after `turn.started` is recorded.
    turn_started: Mutex<Option<TurnStartedHook>>,
    /// The host's explicit reload entry point, when one was installed.
    refresher: Option<Arc<dyn SessionRefresher>>,
    /// Whether the first message of this session is sent to the summarizer for a
    /// title. See [`Session::set_auto_title`].
    auto_title: bool,
    /// The best-effort title request started for the first message, kept so a
    /// session that ends or drops first cancels it before the emitter is released.
    title_task: Option<tokio::task::JoinHandle<()>>,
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
            last_usage: None,
            tools_disabled: false,
            tools_refused: false,
            last_reply_truncated: false,
            steered: BTreeSet::new(),
            turn_started: Mutex::new(None),
            refresher: None,
            auto_title: false,
            title_task: None,
            steering: Steering::default(),
            aside: AsideSeed::default(),
        };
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
                    provider.encoder_version(),
                )
            })
            .and_then(|causes| cache_reset_note(&causes));
        emitter.commit(EventPayload::SessionResumed {
            schema_version: servo_agent_sdk::EVENT_SCHEMA_VERSION,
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
            last_usage: None,
            tools_disabled: false,
            tools_refused: false,
            last_reply_truncated: false,
            steered: BTreeSet::new(),
            turn_started: Mutex::new(None),
            refresher: None,
            auto_title: false,
            title_task: None,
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
        session.publish_aside();
        session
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
    /// `session.created` the first message commits names the model it chose.
    pub fn set_model(&mut self, spec: &str) -> Result<ModelChoice> {
        let providers = self.settings.providers.as_ref().ok_or_else(|| {
            Error::Other("this session cannot change model: it was started without one".to_owned())
        })?;
        let (provider, choice, reasoning, redaction) = providers.resolve_with_redaction(spec)?;
        if choice == self.model_choice() {
            return Ok(choice);
        }
        self.redaction.add_seeds(redaction);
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
        // The check and the seal are one critical section with a commit of the
        // record: a commit landing between them would write the old model and
        // nothing would say the session switched, so this waits for it and then
        // writes the switch, or seals into a record the commit has not taken yet.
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
        // A switch before the first turn is part of what this session is, so the
        // record waiting to be written says the model it was switched to.
        self.identity.seal(self.identity_records());
        if let Some(selector) = &self.selector {
            selector.set(self.model_selector());
        }
        self.sync_reasoning();
        self.publish_aside();
        Ok(choice)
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
    }

    /// Whether the last turn's final reply stopped at the output token limit.
    #[must_use]
    pub fn last_reply_truncated(&self) -> bool {
        self.last_reply_truncated
    }

    /// Hand the hooks the handle a command running in this session is given, so a
    /// hook can start a child or edit the context as a command can.
    pub fn set_session_handle(&mut self, handle: Arc<dyn servo_agent_sdk::SessionHandle>) {
        self.hooks.set_session_handle(handle);
    }

    /// Hand the session the cell a command's handle reads its context from.
    pub fn share_context(&mut self, shared: &SharedContext) {
        self.context_share = Some(shared.clone());
        self.sync_context();
    }

    /// Tell the hooks the model and its window and publish the context a command
    /// can read, as the transcript stands now.
    fn sync_context(&self) {
        self.hooks.set_view(servo_agent_sdk::SessionView {
            model: Some(servo_agent_sdk::ModelRef {
                provider: self.settings.provider.clone(),
                model: self.settings.model.clone(),
            }),
            api: Some(self.settings.api.clone()),
            context_window: self.settings.reasoning.context_window,
            last_usage: self.last_usage,
            depth: self.settings.depth,
        });
        if let Some(shared) = &self.context_share {
            shared.sync_transcript(&self.transcript);
            shared.set(ContextInfo {
                entries: self.context_entries(),
                last_input_tokens: self.last_input_tokens,
                limit: self.settings.reasoning.context_window,
                edits: Vec::new(),
                prompt_cache: self.settings.reasoning.caching != CacheMode::None,
            });
        }
    }

    /// The messages an edit can name. A tool result has no id of its own, so its
    /// size is counted into the assistant message that made the call.
    fn context_entries(&self) -> Vec<ContextEntry> {
        let mut entries: Vec<ContextEntry> = Vec::new();
        let mut owners: BTreeMap<&CallId, usize> = BTreeMap::new();
        let mut logged = 0;
        for (id, message) in &self.transcript {
            if let Message::Tool { tool_call_id, .. } = message {
                if let Some(owner) = owners.get(tool_call_id) {
                    entries[*owner].bytes += message.text().len();
                }
                continue;
            }
            if self.logged.get(logged) != Some(id) {
                continue;
            }
            logged += 1;
            let (role, bytes) = match message {
                Message::User { .. } => ("user", message.text().len()),
                Message::Developer { .. } => ("developer", message.text().len()),
                Message::Assistant { blocks } => {
                    let mut arguments = 0;
                    for block in blocks {
                        if let AssistantBlock::ToolCall(call) = block {
                            owners.insert(&call.call_id, entries.len());
                            arguments += call.arguments_raw.len();
                        }
                    }
                    ("assistant", message.text().len() + arguments)
                }
                Message::Tool { .. } => continue,
                _ => ("unknown", 0),
            };
            entries.push(ContextEntry {
                id: id.clone(),
                role,
                bytes,
                steered: self.steered.contains(id),
            });
        }
        entries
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
                let parsed = ReasoningEffort::parse(raw)?;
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
        self.title_task = Some(tokio::spawn(async move {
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
        }));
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
        let mut snapshot = self.emitter.history();
        snapshot.session = Some(self.info());
        snapshot.messages = self.messages();
        snapshot.ids = ids;
        snapshot.last_message_id = self.logged.last().cloned();
        snapshot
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
        self.identity.seal(self.identity_records());
        self.sync_reasoning();
        self.publish_aside();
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
            removed
                .run_session_end(SessionEndInput::new(before, EndReason::Completed), None)
                .await;
            let info = self.info();
            added
                .run_session_start(SessionStartInput::new(info), None)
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
    /// that cannot be taken (empty, too large, not an image or a PDF, or a kind
    /// the model is declared not to accept) refuses the whole message and leaves
    /// the log as it was.
    pub async fn send_with(
        &mut self,
        input: &str,
        attachments: Vec<Attachment>,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        let turn_id = TurnId::from(self.mint("turn"));
        self.send_as_with(turn_id, input, attachments, cancel).await
    }

    /// Be told once the next turn's start has been recorded, or why it could
    /// not be.
    pub(crate) fn on_turn_started(&self, started: impl FnOnce(Result<()>) + Send + 'static) {
        *self
            .turn_started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(started));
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
        let info = self.info();
        self.hooks
            .run_session_start(SessionStartInput::new(info), None)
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
        if let Some(title) = self.title_task.take() {
            title.abort();
            let _ = title.await;
        }
        // A plugin's session-end hook learns that this is a real close rather
        // than the removal of its hooks during a reload.
        self.hooks.set_ending(true);
        // Before the hooks, because this is the expensive one: a shim outlives the
        // `bash` call that started it, and a command still running is waited for
        // while the writer is still here to record its `command.finished`.
        let stopped = self.stop_commands().await;
        let info = self.info();
        self.hooks
            .run_session_end(SessionEndInput::new(info, reason), None)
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
        let started = self
            .turn_started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(started) = started {
            started(match self.emitter.failure() {
                Some(error) => Err(store_error(error)),
                None => Ok(()),
            });
        }
    }

    /// Commit a turn's ending, whatever the reason it ended for.
    ///
    /// Closed before the record is made: a sink that records the ending and then
    /// unwinds must not leave the turn open, or the unwind that follows would end
    /// a finished turn a second time and say it was an error.
    fn turn_finished(
        &mut self,
        turn_id: &TurnId,
        reason: TurnReason,
        stopped_by: Option<StoppedBy>,
    ) {
        self.open = None;
        self.emitter.commit(EventPayload::TurnFinished {
            turn_id: turn_id.clone(),
            reason,
            stopped_by,
        });
        // What a surface asks of an idle session is read from here, so it has to
        // include the turn that just ended.
        self.sync_context();
    }

    /// Finish the turn a panic left open, so the log says how it ended.
    ///
    /// The unwind is caught outside the turn, which is also outside everything
    /// the turn knows: the calls its last reply announced, and which of them have
    /// results. Both are in the transcript. A turn left open is read back by the
    /// next resume as `interrupted` — a person stopping the session and a plugin
    /// panicking would look the same — and its unanswered calls would be repaired
    /// then instead of now, by a process that has to guess what the panic meant.
    pub(crate) fn abandon_turn(&mut self) {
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
                    Message::Assistant { .. } => Some(message.tool_calls()),
                    _ => None,
                })
                .unwrap_or_default()
        });
        // Both a call that never ran and one that was running when the provider
        // panicked produce nothing the log can vouch for, which is what the
        // synthesized result says.
        self.answer_unrun_calls(&calls, just_announcing);
        self.turn_finished(&turn_id, TurnReason::Error, None);
    }

    /// The record of a turn a plugin ended before the model was asked: it started,
    /// and who ended it is on the turn.
    fn stop_turn(&mut self, turn_id: &TurnId, verdict: &Verdict) -> Turn {
        self.turn_started(turn_id);
        self.finish_stopped(turn_id, verdict)
    }

    /// Close a turn a plugin ended, naming the plugin on the record and on the turn
    /// the caller is handed: a surface that never reads the log still learns who
    /// stopped it.
    fn finish_stopped(&mut self, turn_id: &TurnId, verdict: &Verdict) -> Turn {
        let stopped_by = stopped_by(verdict);
        self.turn_finished(turn_id, TurnReason::Stopped, stopped_by.clone());
        Turn {
            reason: TurnReason::Stopped,
            stopped_by,
        }
    }

    /// Close a turn a cancel ended, and report the ending its caller waits on.
    fn finish_interrupted(&mut self, turn_id: &TurnId) -> Turn {
        self.turn_finished(turn_id, TurnReason::Interrupted, None);
        Turn {
            reason: TurnReason::Interrupted,
            stopped_by: None,
        }
    }

    /// The session as `session.created` recorded it, with this run's prompt and
    /// model: what a hook at either end of the session is shown.
    fn info(&self) -> SessionInfo {
        SessionInfo::new(
            self.settings.session_id.clone(),
            self.settings.cwd.clone(),
            self.settings.model.clone(),
            self.settings.provider.clone(),
            self.settings.api.clone(),
            self.settings.executor.clone(),
            self.settings.servo_version.clone(),
            self.prompt_sha256.clone(),
            self.settings.reasoning_effort.clone(),
        )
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
        self.transcript.push((msg_id, Message::User { content }));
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
            let Message::User { content } = message else {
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
            let Message::User { content } = message else {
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
    async fn deliver_steering(&mut self, cancel: &CancellationToken) -> Option<Verdict> {
        while !cancel.is_cancelled() {
            let mut text = self.steering.pop()?;
            if self.hooks.has(HookPoint::UserMessage) {
                let typed = text.clone();
                let (edited, verdict) = self
                    .hooks
                    .run_user_message(UserMessageInput::new(text), Some(cancel))
                    .await;
                text = edited.input;
                // A cancel that landed while the hooks ran leaves the chain
                // answering `Continue` for hooks that never finished, so the input
                // cannot be committed as though they had: it goes back as typed,
                // for the task that drives the session to run as a turn of its own,
                // hooks and all.
                if cancel.is_cancelled() {
                    self.steering.restore(typed);
                    return None;
                }
                if verdict.is_stop() {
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
        self.degrade_noted.store(false, Ordering::Relaxed);
        // A turn can be stopped before it begins. Stopping it before its input is
        // committed is what keeps the log a valid conversation: an input with no
        // reply is one the next request would have to explain, and a plugin that
        // ends a turn has refused to answer rather than answered nothing.
        if self.hooks.has(HookPoint::TurnStart) {
            let messages = self.messages();
            let verdict = self
                .hooks
                .run_turn_start(TurnStartInput::new(turn_id.clone(), messages), Some(cancel))
                .await;
            if cancel.is_cancelled() {
                self.turn_started(&turn_id);
                return Ok(self.finish_interrupted(&turn_id));
            }
            if verdict.is_stop() {
                return Ok(self.stop_turn(&turn_id, &verdict));
            }
        }

        match origin {
            TurnOrigin::User => {
                let mut text = input.to_owned();
                if self.hooks.has(HookPoint::UserMessage) {
                    let (edited, verdict) = self
                        .hooks
                        .run_user_message(UserMessageInput::new(text), Some(cancel))
                        .await;
                    text = edited.input;
                    if cancel.is_cancelled() {
                        self.turn_started(&turn_id);
                        return Ok(self.finish_interrupted(&turn_id));
                    }
                    if verdict.is_stop() {
                        return Ok(self.stop_turn(&turn_id, &verdict));
                    }
                }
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
                self.record_developer_message(input.to_owned(), trigger);
            }
        }

        self.turn_started(&turn_id);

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
            if let Some(verdict) = self.deliver_steering(cancel).await {
                return Ok(self.finish_stopped(&turn_id, &verdict));
            }

            let reply = match self.round(&turn_id, cancel).await {
                Round::Reply(reply) => reply,
                Round::Interrupted(reply) => {
                    // A cancelled round that produced nothing is not a reply: the
                    // log records that the model was asked and nothing came back,
                    // not an empty message the transcript would have to carry.
                    let calls = if !reply.text().is_empty() || !reply.calls().is_empty() {
                        self.record_response(reply, true, &turn_id, cancel).await?
                    } else {
                        Vec::new()
                    };
                    // A call that arrived in full but never ran still needs a
                    // result, or the next request would be an invalid conversation.
                    self.answer_unrun_calls(&calls, false);
                    self.turn_finished(&turn_id, TurnReason::Interrupted, None);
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
                    if !said.text().is_empty() {
                        let blocks = said
                            .blocks
                            .into_iter()
                            .filter(|block| !matches!(block, ReplyBlock::ToolCall { .. }))
                            .collect();
                        let text_only = Reply {
                            blocks,
                            calls: BTreeMap::new(),
                            finish: Some(FinishReason::new(FinishReason::ERROR)),
                            ..said
                        };
                        self.record_response(text_only, true, &turn_id, cancel)
                            .await?;
                    }
                    self.turn_finished(&turn_id, TurnReason::Error, None);
                    return Err(redacted);
                }
                Round::Stopped(verdict) => {
                    // The input is already in the log, so the turn ends with a
                    // reason rather than vanishing: a plugin that caps requests says
                    // so on the turn whose request it refused.
                    return Ok(self.finish_stopped(&turn_id, &verdict));
                }
            };

            let finish = finish_of(&reply);
            // Decided before the reply is committed, because committing it is what
            // makes it the turn's last: from the moment the inbox is shut an input
            // queues instead, and until then one already accepted is read before
            // the turn may end. A reply with calls is never the last.
            let unenumerated = finish.is_unenumerated();
            let last = (reply.calls().is_empty() || unenumerated) && self.steering.close_if_empty();
            let calls = self.record_response(reply, false, &turn_id, cancel).await?;

            // A cancel that arrived while the reply was being recorded — a
            // `model.response` hook is where one does — ends the turn here. A reply
            // with no calls has no call for the check below to stop in front of,
            // and finishing it as completed would lose the interrupt.
            if cancel.is_cancelled() {
                self.answer_unrun_calls(&calls, false);
                self.turn_finished(&turn_id, TurnReason::Interrupted, None);
                return Ok(Turn {
                    reason: TurnReason::Interrupted,
                    stopped_by: None,
                });
            }

            if unenumerated {
                self.emitter.commit(EventPayload::Warning {
                    code: "finish_reason".to_owned(),
                    message: format!(
                        "the reply ended with an unenumerated finish_reason `{}`; the turn ends here",
                        finish.as_str()
                    ),
                });
                self.answer_unrun_calls(&calls, false);
                self.turn_finished(&turn_id, TurnReason::Completed, None);
                return Ok(Turn {
                    reason: TurnReason::Completed,
                    stopped_by: None,
                });
            }

            if calls.is_empty() {
                // Set from every reply with no calls, not only a cut one: a reply
                // that hit the limit can be followed by another in the same turn when
                // steered input arrived, and the answer is the last one.
                self.last_reply_truncated = finish.is_length();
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
                self.turn_finished(&turn_id, TurnReason::Completed, None);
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
                self.turn_finished(&turn_id, TurnReason::Interrupted, None);
                return Ok(Turn {
                    reason: TurnReason::Interrupted,
                    stopped_by: None,
                });
            }
        }
    }

    /// One model round: encode, send with retries, and fold the stream back into
    /// a reply. The events it commits are the whole record of the attempt.
    async fn round(&self, turn_id: &TurnId, cancel: &CancellationToken) -> Round {
        let snapshot = self.context_snapshot();
        let mut request = ModelRequest::new(
            self.prompt.text().to_owned(),
            self.context_policy.view(&snapshot),
            if self.tools_disabled {
                Vec::new()
            } else {
                ToolDefinition::bash()
            },
            self.settings.params.clone(),
            self.effective_effort().cloned(),
            self.settings.reasoning.caching == CacheMode::Markers,
            servo_agent_sdk::Media::default(),
        );
        // The ids the request cites are the session's, not the request's: they name
        // the transcript the round was built from, so a hook that changes what is
        // sent changes what the model reads rather than what the log says it read.
        let message_ids = self.logged.clone();
        // Asked once per round rather than per attempt: a hook that describes the
        // request is describing the round, and a retry is the same round sent again.
        if self.hooks.has(HookPoint::ModelRequest) {
            let (edited, verdict) = self
                .hooks
                .run_model_request(ModelRequestInput::new(request), Some(cancel))
                .await;
            request = edited.request;
            if verdict.is_stop() {
                return Round::Stopped(verdict);
            }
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
                     provider `{}` model `{}` is declared not to accept them. They stay in the \
                     log and are sent again to a model that takes them",
                    left_out
                        .iter()
                        .map(|part| part.as_str())
                        .collect::<Vec<_>>()
                        .join(" and "),
                    self.settings.provider,
                    self.settings.model,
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
                let mut tool_slots = ToolCallSlots::default();
                while let Some(delta) = futures::StreamExt::next(&mut stream).await {
                    let delta = match delta {
                        Ok(delta) => tool_slots.admit(delta),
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
                // cannot read it. Said once, where the person can act on it.
                if self.settings.reasoning.parts.is_none()
                    && matches!(redacted.status(), Some(400 | 415 | 422))
                    && request.messages.iter().any(carries_attachment)
                {
                    emitter.commit(EventPayload::Warning {
                        code: ATTACHMENTS_WARNING.to_owned(),
                        message: format!(
                            "the endpoint refused a request that carried an attachment; if \
                             `{}` cannot read images or PDFs, {PARTS_CAPABILITIES_HINT} so \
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
            for block in &mut reply.blocks {
                match block {
                    ReplyBlock::Reasoning { text, .. } | ReplyBlock::Text { text } => {
                        pass.text(text);
                    }
                    ReplyBlock::ToolCall { .. } => {}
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
                self.turn_finished(turn_id, TurnReason::Error, None);
                return Err(error);
            }
        };
        let calls = reply.calls();
        if self.hooks.has(HookPoint::ModelResponse) {
            // Read-only: the reply is what the model said, so a hook may watch it
            // and may not edit the transcript's account of it.
            let seen = ModelReply::from_blocks(reply.blocks(), finish.clone(), reply.usage);
            self.hooks
                .run_model_response(ModelResponseInput::new(seen), Some(cancel))
                .await;
        }
        let msg_id = MsgId::from(self.mint("msg"));
        self.logged.push(msg_id.clone());
        // Set before the commit and cleared once the transcript holds the reply:
        // the sink the commit hands the event to can panic, and a log that names
        // these calls with no transcript behind them is what `abandon_turn` has to
        // answer for.
        let blocks = reply.blocks();
        self.announcing = Some(calls.clone());
        self.just_announcing = true;
        self.emitter.commit(EventPayload::ModelResponse {
            req_id: reply.req_id,
            msg_id: msg_id.clone(),
            blocks: blocks.clone(),
            finish_reason: finish,
            usage: reply.usage,
            latency_ms: reply.latency_ms,
            thought_ms: reply.thought_ms,
            reply_blob: blob,
            interrupted,
        });
        // A reply that reports no usage (zero, or an interrupted one) says nothing
        // about the context's size, so the last reading stands.
        if reply.usage.input_tokens > 0 {
            self.last_input_tokens = Some(reply.usage.input_tokens);
            self.last_usage = Some(reply.usage);
        }
        self.transcript
            .push((msg_id, Message::assistant_blocks(blocks)));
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
        let parsed =
            crate::response::ParsedReply::from_reply(reply.blocks(), finish.clone(), reply.usage);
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
        } else if call.name != BASH_TOOL_NAME {
            Err(format!(
                "unknown tool `{}`; only `{BASH_TOOL_NAME}` is available",
                call.name
            ))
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
                        shell_reset: false,
                        cwd: None,
                        outcome: servo_agent_sdk::protocol::ExecOutcome::new(0, note.clone())
                            .with_exit_code(None)
                            .with_signal(None)
                            .with_timed_out(false)
                            .with_interrupted(false)
                            .with_output_path(None)
                            .with_output_bytes(note.len() as u64)
                            .with_output_lines(1)
                            .with_binary(false),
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
        if self.hooks.has(HookPoint::ToolBefore) {
            let (edited, verdict) = self
                .hooks
                .run_tool_before(ToolBeforeInput::new(call), Some(cancel))
                .await;
            call = edited.call;
            if let Verdict::Deny { plugin, reason } = verdict {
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
        let pass = self.redaction.pass();
        let tap = RedactingTap::tool(&self.emitter, call_id.clone(), pass.clone());
        let call = ShellCall {
            call_id: call_id.as_str(),
            command: &args.command,
            dir: args.dir.as_deref(),
            timeout_s: args.timeout,
            grant: None,
        };
        let mut outcome = self
            .shell
            .run_with_clock_and_redaction(
                call,
                cancel,
                Some(&tap),
                pass.as_ref(),
                Some(clock.clock()),
            )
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
        tap.finish();

        let (payload, content) = match outcome {
            Ok(outcome) => self.ran(&call_id, outcome, note.as_deref(), cancel).await,
            Err(error) => {
                let mut note = error.to_string();
                if let Some(pass) = self.redaction.pass() {
                    pass.text(&mut note);
                }
                let payload = EventPayload::ToolFinished {
                    call_id: call_id.clone(),
                    shell_reset: false,
                    cwd: None,
                    outcome: servo_agent_sdk::protocol::ExecOutcome::new(0, note.clone())
                        .with_exit_code(None)
                        .with_signal(None)
                        .with_timed_out(false)
                        .with_interrupted(false)
                        .with_output_path(None)
                        .with_output_bytes(note.len() as u64)
                        .with_output_lines(1)
                        .with_binary(false),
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
            shell_reset: false,
            cwd: Some(outcome.cwd.display().to_string()),
            outcome: servo_agent_sdk::protocol::ExecOutcome::new(
                output.duration_ms,
                output.text.clone(),
            )
            .with_exit_code(output.exit_code)
            .with_signal(output.signal)
            .with_timed_out(output.timed_out)
            .with_interrupted(output.interrupted)
            .with_output_path(
                output
                    .output_path
                    .as_ref()
                    .map(|path| path.display().to_string()),
            )
            .with_output_bytes(output.output_bytes)
            .with_output_lines(output.output_lines)
            .with_binary(output.binary),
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
            let (edited, _) = self
                .hooks
                .run_tool_after(ToolAfterInput::new(output), Some(cancel))
                .await;
            output = edited.output;
        }
        output
    }

    ///
    /// The transcript takes the result before the record is made: a sink that
    /// records it and then unwinds would otherwise leave the log with a result
    /// the transcript never took, and the abandonment would synthesize a second
    /// one for the same call.
    fn finish_tool(&mut self, call_id: &CallId, payload: EventPayload, content: String) {
        let is_error = match &payload {
            EventPayload::ToolVetoed { .. } => true,
            EventPayload::ToolFinished { outcome, .. } => outcome.is_error(),
            _ => false,
        };
        self.transcript.push((
            MsgId::from(self.mint("msg")),
            Message::tool(
                call_id.clone(),
                vec![ContentPart::Text { text: content }],
                is_error,
            ),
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
                    shell_reset: false,
                    cwd: None,
                    outcome: servo_agent_sdk::protocol::ExecOutcome::new(0, String::new())
                        .with_exit_code(None)
                        .with_signal(None)
                        .with_timed_out(false)
                        .with_interrupted(true)
                        .with_output_path(None)
                        .with_output_bytes(0)
                        .with_output_lines(0)
                        .with_binary(false),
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
    encoder_version: u32,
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
    if last_api == api && last_version != encoder_version {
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
    chain.set_view(servo_agent_sdk::SessionView {
        model: Some(servo_agent_sdk::ModelRef {
            provider: settings.provider.clone(),
            model: settings.model.clone(),
        }),
        api: Some(settings.api.clone()),
        context_window: settings.reasoning.context_window,
        last_usage: None,
        depth: settings.depth,
    });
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
    BashOutput::new(
        call_id.clone(),
        outcome.status.code,
        outcome.status.signal,
        outcome.stopped == Some(Stop::Timeout),
        outcome.stopped == Some(Stop::Cancelled),
        outcome.duration.as_millis() as u64,
        outcome.output.clone(),
        outcome.truncation.is_some(),
        outcome.output_path.clone(),
        outcome.output_bytes,
        outcome.output_lines,
        outcome.binary,
    )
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
            _ => continue,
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
            _ => Leftover::LeftAlone,
        })
        .min_by_key(rank)
}

/// The `warning` code for what attachments did to a request.
const ATTACHMENTS_WARNING: &str = "attachments";

/// The kind of input a part is and the blob it cites, when it is an attachment.
fn attachment_of(part: &ContentPart) -> Option<(Part, &BlobRef)> {
    match part {
        ContentPart::Image { blob, .. } => Some((Part::Image, blob)),
        ContentPart::Document { blob, .. } => Some((Part::Pdf, blob)),
        _ => None,
    }
}

/// Whether a message from the person holds an attachment.
fn carries_attachment(message: &Message) -> bool {
    matches!(message, Message::User { content } if content.iter().any(|part| attachment_of(part).is_some()))
}

/// What the model is told in place of an attachment it is declared not to take.
fn omitted_note(part: &ContentPart, model: &str) -> String {
    let (label, plural, name) = match part {
        ContentPart::Document { name, .. } => ("PDF", "PDFs", Some(name.as_str())),
        ContentPart::Image { name, .. } => ("image", "images", name.as_deref()),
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
/// Where a running command's live output is shown.
pub(super) enum TapTarget {
    Tool(CallId),
    Shell(CallId),
}

/// A running command's output, sent as it arrives and dropped with the command.
///
/// Both a model's tool call and a person's `!` command use this tap: the output
/// is redacted before it is shown, with the stream redactor that holds back a
/// tail that may still become a secret, so a secret split across two reads is
/// not shown by the read that completes it.
pub(super) struct RedactingTap<'a> {
    emitter: &'a Emitter,
    target: TapTarget,
    pass: Option<RedactionPass>,
    held: Mutex<StreamedField>,
}

impl<'a> RedactingTap<'a> {
    pub(super) fn tool(emitter: &'a Emitter, call_id: CallId, pass: Option<RedactionPass>) -> Self {
        Self::new(emitter, TapTarget::Tool(call_id), pass)
    }

    pub(super) fn shell(
        emitter: &'a Emitter,
        shell_id: CallId,
        pass: Option<RedactionPass>,
    ) -> Self {
        Self::new(emitter, TapTarget::Shell(shell_id), pass)
    }

    fn new(emitter: &'a Emitter, target: TapTarget, pass: Option<RedactionPass>) -> Self {
        Self {
            emitter,
            target,
            pass,
            held: Mutex::default(),
        }
    }

    fn show(&self, data: String) {
        match &self.target {
            TapTarget::Tool(call_id) => {
                self.emitter.transient(EventPayload::ToolOutput {
                    call_id: call_id.clone(),
                    data,
                });
            }
            TapTarget::Shell(shell_id) => {
                self.emitter.transient(EventPayload::ShellOutput {
                    shell_id: shell_id.clone(),
                    data,
                });
            }
        }
    }

    /// Show what the redactor was still holding back, now that nothing more comes.
    pub(super) fn finish(&self) {
        let Some(pass) = &self.pass else { return };
        let rest = self
            .held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .finish(pass);
        if let Some(rest) = rest {
            self.show(rest);
        }
    }
}

impl OutputTap for RedactingTap<'_> {
    fn output(&self, data: &str) {
        let Some(pass) = &self.pass else {
            return self.show(data.to_owned());
        };
        let safe = self
            .held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(data, pass);
        if let Some(safe) = safe {
            self.show(safe);
        }
    }
}

/// Cap on a fallback redactor's held text. A redactor that does not expose a
/// bounded stream has its partial field shown as a marker at this point and
/// the rest withheld, so a huge open construct cannot grow memory or leak.
const MAX_FALLBACK_HOLD: usize = 16 * 1024;

/// A streamed field with a redactor active: safe prefixes leave as they arrive
/// and the held-back tail is flushed when the stream ends.
#[derive(Default)]
struct StreamedField {
    pending: String,
    stream: Option<Box<dyn servo_agent_sdk::RedactionStream>>,
    withheld: bool,
}

impl StreamedField {
    fn has_pending(&self) -> bool {
        !self.pending.is_empty() || self.stream.as_ref().is_some_and(|stream| stream.holding())
    }

    fn push(&mut self, fragment: &str, pass: &RedactionPass) -> Option<String> {
        if self.withheld {
            return None;
        }
        if self.stream.is_none() {
            self.stream = pass.streamer();
        }
        if let Some(stream) = self.stream.as_mut() {
            let emitted = stream.push(fragment);
            return (!emitted.is_empty()).then_some(emitted);
        }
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
        if !self.pending.is_empty() && self.pending.len() > MAX_FALLBACK_HOLD {
            self.pending.clear();
            self.withheld = true;
            if emitted.is_empty() {
                emitted.push_str("[redacted]");
            }
        }
        (!emitted.is_empty()).then_some(emitted)
    }

    fn finish(&mut self, pass: &RedactionPass) -> Option<String> {
        if self.withheld {
            return None;
        }
        if let Some(stream) = self.stream.as_mut() {
            let text = stream.finish();
            return (!text.is_empty()).then_some(text);
        }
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
    reasoning_opaque: Option<ProviderOpaque>,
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
            ModelDelta::Reasoning { text, opaque } => {
                if opaque.is_some() {
                    self.reasoning_opaque.clone_from(opaque);
                }
                if let Some(text) = self.reasoning.push(text, pass) {
                    let opaque = self.reasoning_opaque.take();
                    if let Some(event) =
                        delta_event(req_id, &ModelDelta::Reasoning { text, opaque })
                    {
                        events.push(event);
                    }
                } else if !self.reasoning.has_pending()
                    && let Some(opaque) = self.reasoning_opaque.take()
                {
                    if let Some(event) = delta_event(
                        req_id,
                        &ModelDelta::Reasoning {
                            text: String::new(),
                            opaque: Some(opaque),
                        },
                    ) {
                        events.push(event);
                    }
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
            ModelDelta::Finish { .. } => {}
            _ => {}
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
        let opaque = self.reasoning_opaque.take();
        if let Some(text) = self.reasoning.finish(pass) {
            if let Some(event) = delta_event(req_id, &ModelDelta::Reasoning { text, opaque }) {
                events.push(event);
            }
        } else if let Some(opaque) = opaque
            && let Some(event) = delta_event(
                req_id,
                &ModelDelta::Reasoning {
                    text: String::new(),
                    opaque: Some(opaque),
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
    seen: BTreeMap<u32, (Option<CallId>, Option<String>, Option<ProviderOpaque>)>,
}

impl StreamedToolMeta {
    fn push(
        &mut self,
        req_id: &ReqId,
        delta: &ModelDelta,
        pass: &RedactionPass,
    ) -> Option<EventPayload> {
        let ModelDelta::ToolCall {
            index,
            id,
            name,
            opaque,
            ..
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
        let (prior_id, prior_name, prior_opaque) =
            self.seen.get(index).cloned().unwrap_or((None, None, None));
        let id = id.clone();
        let id_changed = id.is_some() && id != prior_id;
        let name = name.clone().map(|mut name| {
            pass.text(&mut name);
            name
        });
        let name_changed = name.is_some() && name != prior_name;
        let opaque_changed = opaque.is_some() && *opaque != prior_opaque;
        if !id_changed && !name_changed && !opaque_changed {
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
                if opaque_changed {
                    opaque.clone()
                } else {
                    prior_opaque
                },
            ),
        );
        let metadata = ModelDelta::ToolCall {
            index: *index,
            id: if id_changed { id } else { None },
            name: if name_changed { name } else { None },
            arguments: None,
            opaque: if opaque_changed { opaque.clone() } else { None },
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
            opaque: call.opaque.clone(),
        };
        if let Some(event) = delta_event(req_id, &delta) {
            events.push(event);
        }
    }
    events
}

fn delta_event(req_id: &ReqId, delta: &ModelDelta) -> Option<EventPayload> {
    let (reasoning, text, tool_call_delta, opaque) = match delta {
        ModelDelta::Reasoning { text, opaque } => (Some(text.clone()), None, None, opaque.clone()),
        ModelDelta::Text { text } => (None, Some(text.clone()), None, None),
        ModelDelta::ToolCall {
            index,
            id,
            name,
            arguments,
            opaque,
        } => (
            None,
            None,
            Some(ToolCallDelta::new(
                *index,
                id.clone(),
                name.clone(),
                arguments.clone(),
            )),
            opaque.clone(),
        ),
        ModelDelta::Finish { .. } => return None,
        _ => return None,
    };
    Some(EventPayload::ModelDelta {
        req_id: req_id.clone(),
        reasoning,
        text,
        tool_call_delta,
        opaque,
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
        Verdict::Stop { plugin, reason } => Some(StoppedBy::new(plugin.clone(), reason.clone())),
        Verdict::Continue | Verdict::Deny { .. } => None,
    }
}

/// The turn is not closed: the log cannot take a `turn.finished` it would trust
/// either, so the session stops mid-turn and recovery finishes it the next time
/// the session is opened.
fn store_error(error: SinkError) -> Error {
    Error::Other(format!("the session log could not be written: {error}"))
}

/// One block of a reply as it is assembled from deltas.
#[derive(Clone, Debug)]
enum ReplyBlock {
    Reasoning {
        text: String,
        opaque: Option<ProviderOpaque>,
    },
    Text {
        text: String,
    },
    ToolCall {
        index: u32,
    },
}

/// What the model said, assembled from its deltas.
///
/// Blocks stay in the order the provider emitted them, so a thought that follows
/// text or a call that precedes a later thought is sent back the same way.
#[derive(Clone, Debug)]
struct Reply {
    req_id: ReqId,
    blocks: Vec<ReplyBlock>,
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
            blocks: Vec::new(),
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
    opaque: Option<ProviderOpaque>,
}

/// Assigns each streamed call an index no other call holds.
///
/// The wire index identifies a call only among an endpoint's own stream. An
/// endpoint that sends every parallel call whole with index 0 or no index
/// would merge them, so a non-empty id that differs from the call holding the
/// index opens a new slot; fragments without an id keep writing the latest
/// call for their index.
#[derive(Default)]
struct ToolCallSlots {
    entries: Vec<StreamedCallSlot>,
    used: BTreeSet<u32>,
}

struct StreamedCallSlot {
    source: u32,
    id: Option<CallId>,
    index: u32,
}

impl ToolCallSlots {
    fn admit(&mut self, delta: ModelDelta) -> ModelDelta {
        let ModelDelta::ToolCall {
            index: source,
            id,
            name,
            arguments,
            opaque,
        } = delta
        else {
            return delta;
        };
        let id = id.filter(|id| !id.as_str().is_empty());
        let found = match &id {
            Some(wanted) => self
                .entries
                .iter()
                .position(|slot| slot.id.as_ref() == Some(wanted))
                .or_else(|| {
                    self.entries
                        .iter()
                        .rposition(|slot| slot.source == source && slot.id.is_none())
                }),
            None => self.entries.iter().rposition(|slot| slot.source == source),
        };
        let index = match found {
            Some(at) => {
                let slot = &mut self.entries[at];
                if slot.id.is_none() {
                    slot.id.clone_from(&id);
                }
                slot.source = source;
                slot.index
            }
            None => {
                let index = if self.used.insert(source) {
                    source
                } else {
                    let mut candidate = self
                        .used
                        .iter()
                        .next_back()
                        .map_or(0, |max| max.saturating_add(1));
                    while !self.used.insert(candidate) {
                        candidate = candidate.saturating_add(1);
                    }
                    candidate
                };
                self.entries.push(StreamedCallSlot {
                    source,
                    id: id.clone(),
                    index,
                });
                index
            }
        };
        ModelDelta::ToolCall {
            index,
            id,
            name,
            arguments,
            opaque,
        }
    }
}

impl Reply {
    fn apply(&mut self, delta: ModelDelta) {
        match delta {
            ModelDelta::Reasoning { text, opaque } => {
                if let Some(ReplyBlock::Reasoning {
                    text: last,
                    opaque: last_opaque,
                }) = self.blocks.last_mut()
                {
                    last.push_str(&text);
                    if opaque.is_some() {
                        *last_opaque = opaque;
                    }
                } else {
                    self.blocks.push(ReplyBlock::Reasoning { text, opaque });
                }
            }
            ModelDelta::Text { text } => {
                if let Some(ReplyBlock::Text { text: last }) = self.blocks.last_mut() {
                    last.push_str(&text);
                } else {
                    self.blocks.push(ReplyBlock::Text { text });
                }
            }
            ModelDelta::ToolCall {
                index,
                id,
                name,
                arguments,
                opaque,
            } => {
                if !self.blocks.iter().any(
                    |block| matches!(block, ReplyBlock::ToolCall { index: other } if *other == index),
                ) {
                    self.blocks.push(ReplyBlock::ToolCall { index });
                }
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
                if opaque.is_some() {
                    call.opaque = opaque;
                }
            }
            ModelDelta::Finish {
                finish_reason,
                usage,
            } => {
                self.finish = Some(finish_reason);
                self.usage = usage;
            }
            _ => {}
        }
    }

    /// The blocks in the order the model produced them.
    fn blocks(&self) -> Vec<AssistantBlock> {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                ReplyBlock::Reasoning { text, opaque } => {
                    Some(AssistantBlock::reasoning(text.clone(), opaque.clone()))
                }
                ReplyBlock::Text { text } => Some(AssistantBlock::text(text.clone())),
                ReplyBlock::ToolCall { index } => self.calls.get(index).map(|call| {
                    AssistantBlock::tool_call(
                        ToolCall::new(
                            call.call_id
                                .clone()
                                .unwrap_or_else(|| CallId::from("call_unknown")),
                            call.name.clone().unwrap_or_default(),
                            call.arguments.clone(),
                        )
                        .with_opaque(call.opaque.clone()),
                    )
                }),
            })
            .collect()
    }

    /// The answer text, without thoughts or calls.
    fn text(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                ReplyBlock::Text { text } => Some(text.as_str()),
                ReplyBlock::Reasoning { .. } | ReplyBlock::ToolCall { .. } => None,
            })
            .collect()
    }

    /// The calls in the order the model made them. A call that arrived without an
    /// id still counts, so the transcript keeps one result per call.
    fn calls(&self) -> Vec<ToolCall> {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                ReplyBlock::ToolCall { index } => self.calls.get(index).map(|call| {
                    ToolCall::new(
                        call.call_id
                            .clone()
                            .unwrap_or_else(|| CallId::from("call_unknown")),
                        call.name.clone().unwrap_or_default(),
                        call.arguments.clone(),
                    )
                    .with_opaque(call.opaque.clone())
                }),
                ReplyBlock::Reasoning { .. } | ReplyBlock::Text { .. } => None,
            })
            .collect()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(title) = &self.title_task {
            title.abort();
        }
    }
}

#[cfg(test)]
mod tests;
