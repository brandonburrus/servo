//! The loop: one `user.message` in, a turn of model calls and tool runs out.
//!
//! The shape is fixed by `spec/tech/sessions.md`: the model is asked, its reply is
//! committed, every tool call it asked for runs in order, and the model is asked
//! again with the results in the transcript. Nothing here branches on the model,
//! the provider, or the frontend, and nothing runs a loop of its own.

use servo_agent_sdk::{ReasoningDelta, TextBlock, TextDelta};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::{self, Write as _};
use std::ops::{ControlFlow, Range};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use servo_agent_sdk::AskingAgent;
use servo_agent_sdk::BackgroundProcesses;
use servo_agent_sdk::Media;
use servo_agent_sdk::NameNote;
use servo_agent_sdk::{
    Allowance, AllowedBy, AssistantBlock, AutomationRun, BASH_TOOL_NAME, BashArgs, BlobRef, CallId,
    CommittedPayload, ContentPart, DefaultTimeout, EventPayload, FinishReason, HookPoint, Message,
    ModelDelta, ModelReply, ModelRequest, MsgId, NameSource, OpeningText, OutputAnnotation,
    OutsideText, PERMISSIONS_ID, PluginRef, PromptPart, PromptReport, PromptSize, ProviderOpaque,
    QueueId, ReapOutcome, ReasoningEffort, ReasoningField, ReasoningInfo, ReqId, SessionId,
    SessionInfo, SessionSource, Sha256Hex, ShellRecord, StopKind, StoppedBy, ToolCall,
    ToolCallDelta, ToolDefinition, Transcript, TranscriptEntry, TransientPayload, TurnId,
    TurnReason, Usage, WakeTrigger, Warning, Withdrawal,
};
use servo_agent_sdk::{
    AnswerResult, ApprovalReport, BashCall, BashOutput, ContextEntry, ContextInfo, ContextPolicy,
    EndReason, Error, FileRule, HookPayload, IdentityContextPolicy, ModelOffers, ModelRequestInput,
    ModelResponseInput, NetworkPolicy, Provider, Reaped, RegisteredCommand, RegisteredHook,
    ReloadReport, Result, SandboxPosture, SessionEndInput, SessionStartInput, SlashCommandEntry,
    ToolAfterInput, ToolBeforeInput, TurnEndInput, TurnStartInput, UserMessageInput, hook_words,
    removed_ids,
};
use tokio_util::sync::CancellationToken;

mod backup;
mod cache_lifetime;
mod elicit;
mod escalation;
mod lines;
mod model_round;
mod opening;
mod owner;
mod permission;
mod person_shell;
mod phase;
mod reasoning;
mod review;
pub(crate) use review::KEPT_DIR;
mod run;
mod standing_prompt;
pub(crate) mod thinking;
mod turn_state;

use backup::Cause;
use cache_lifetime::LastRequest;
pub(crate) use escalation::Approvals;
use escalation::Watch;
pub(crate) use lines::LineHost;
use model_round::Sent;
pub(crate) use owner::asking::{Asked as OwnerAsked, ask as ask_owner};
#[cfg(test)]
pub(crate) use owner::waiting::tests::nobody_at;
pub(crate) use owner::{Nobody, OwnerRequests, Waiting};
pub(crate) use permission::Gate;
#[cfg(test)]
pub(crate) use permission::JobPasses;
use permission::Permitted;
pub(crate) use permission::{Asked, Settled, Subject};
pub(crate) use permission::{
    Checkpoint, Desk, Refusal, checkout_of, not_run, settle_hosted, spelled,
};
use phase::SessionPhase;
use reasoning::ReasoningMemory;
pub(crate) use review::Reviews;
pub use run::{AnswerCheck, HeldRun};
pub(crate) use run::{RunAtWork, RunTime};
use standing_prompt::{MARKERS_CHANGED, PROMPT_CHANGED, Reopened, StandingPrompt};
use thinking::{Recipient, Switch, ThinkingMemory};
pub use turn_state::LastReply;
use turn_state::{Ending, TurnState};

use crate::Attachment;
use crate::accounts::SpendingSources;
use crate::agents::{AgentTable, Directed, Stop as StopAgents};
use crate::aside::{AsideSeed, Seed};
use crate::attention::Moment;
use crate::background::{Background, BackgroundReconciliation};
use crate::changes::ChangeSources;
use crate::child::{ModelSelector, Place, ReasoningSelector, SharedContext};
use crate::clock::now_ms;
use crate::config::{
    CacheMode, PARTS_CAPABILITIES_HINT, Part, REASONING_CAPABILITIES_HINT, ReasoningProfile,
    ResolvedModel,
};
use crate::dispatch::{CallScope, Dispatcher, PreparedCommands};
use crate::events::{Emitter, SinkError};
use crate::hash::sha256_hex;
use crate::hooks::{AfterMessage, HookChain, HookText, Verdict};
use crate::keyed;
use crate::metering::Meter;
use crate::names::{self, Elsewhere, FirstNames, Names};
use crate::outside;
use crate::permissions::{
    History, InShell, Permissions, Remembered, Surroundings, hardened_git_env,
};
use crate::plugins::{RedactionBoundary, RedactionPass};
use crate::prompt::{BASE_PROMPT_MAX_TOKENS, Prompt, estimate_tokens};
use crate::provider::{signs_text, takes_cache_key, thinking_rule};
use crate::queue::Left;
use crate::retry::{RetryPolicy, attempt_with_retry, error_kind};
use crate::shell::{
    CallClocks, Handover, Kept, NamedShells, Outcome, OutputTap, Shell, ShellCall, ShellError,
    ShellState, Stop, applied_timeout,
};
use crate::side_request::Summarizer;
use crate::spending::{Budget, SessionSpending};
use crate::steer::{Accepted, Next, Steering};
use crate::store::{TurnLock, is_chat};
use crate::title::{NameRefusal, chosen_title};
use crate::tree::Turnstile;
use servo_agent_sdk::AttachmentKind;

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

    /// How many bytes `blob` names.
    fn size(&self, blob: &BlobRef) -> Result<u64> {
        self.read(blob).map(|bytes| bytes.len() as u64)
    }

    /// Open the output of a command that a result says was saved at `path`.
    fn output(&self, _path: &str) -> Result<std::fs::File> {
        Err(Error::Other("this session saves no output".to_owned()))
    }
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

    fn size(&self, blob: &BlobRef) -> Result<u64> {
        self.blob_size(blob)
            .map_err(|error| Error::Other(error.to_string()))
    }

    fn output(&self, path: &str) -> Result<std::fs::File> {
        self.open_output(path)
            .map_err(|error| Error::Other(error.to_string()))
    }
}

/// The kind of each attachment, refusing one that is not a file a model can be
/// sent or that the model `settings` names does not take.
pub(crate) fn check_attachments(
    settings: &SessionSettings,
    attachments: &[Attachment],
) -> Result<Vec<AttachmentKind>> {
    let mut kinds = Vec::with_capacity(attachments.len());
    for attachment in attachments {
        let kind = attachment
            .kind()
            .map_err(|error| Error::Invalid(error.to_string()))?;
        if !settings.reasoning.accepts(crate::attachment::part(kind)) {
            return Err(Error::Invalid(settings.reasoning.part_refusal(
                &settings.provider,
                &settings.model,
                crate::attachment::part(kind),
            )));
        }
        kinds.push(kind);
    }
    Ok(kinds)
}

/// Check each attachment against the model `settings` names, then write it to
/// `blobs`, and hand back each one's part, address, and bytes.
///
/// All are checked before any is stored: a message with one bad file is refused
/// whole rather than sent short.
pub(crate) async fn keep_attachments(
    settings: &SessionSettings,
    blobs: Option<Arc<dyn BlobStore>>,
    attachments: Vec<Attachment>,
) -> Result<Vec<(ContentPart, BlobRef, Vec<u8>)>> {
    if attachments.is_empty() {
        return Ok(Vec::new());
    }
    let kinds = check_attachments(settings, &attachments)?;
    let Some(store) = blobs else {
        return Err(Error::Invalid(
            "this session has no blob store, so it cannot keep an attachment".to_owned(),
        ));
    };
    blocking(move || {
        attachments
            .into_iter()
            .zip(kinds)
            .map(|(attachment, kind)| {
                let blob = store.write(attachment.bytes()).map_err(|error| {
                    Error::Other(format!(
                        "attachment {} could not be stored: {error}",
                        attachment.name()
                    ))
                })?;
                let part = kind.content_part(blob.clone(), attachment.name());
                Ok((part, blob, attachment.into_bytes()))
            })
            .collect()
    })
    .await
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
pub(super) type ModelKey = (String, String);

/// Told when the running turn has recorded its start.
type TurnStartedHook = Box<dyn FnOnce(Result<()>) + Send>;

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

/// What the hooks around a model switch are told.
struct SwitchHooks {
    /// Whether the log names the session. No hook runs before.
    started: bool,
    from: serde_json::Value,
    to: serde_json::Value,
    reasoning_changed: bool,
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

    /// The models to go on with, in order, when `model` cannot be reached.
    fn backups(&self, model: &ModelChoice) -> Vec<ResolvedModel> {
        let _ = model;
        Vec::new()
    }

    /// Whether the owner is asked before the first of them is tried.
    fn asks_before_backup(&self) -> bool {
        false
    }

    /// [`resolve_with_redaction`](Self::resolve_with_redaction) for a backup, which is
    /// served from its own provider's endpoint whatever the environment says of the
    /// default one.
    fn resolve_backup(&self, model: &ResolvedModel) -> Result<ResolvedProviderWithRedaction> {
        self.resolve_with_redaction(&format!("{}/{}", model.provider, model.id))
    }

    /// The models a session could switch to, as `asked` says it stands. A host that
    /// has none to offer refuses.
    fn offers(&self, asked: OffersAsked) -> futures::future::BoxFuture<'_, Result<ModelOffers>> {
        let _ = asked;
        Box::pin(std::future::ready(Err(Error::Invalid(
            "this host has no models to offer".to_owned(),
        ))))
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

    /// The models to ask, in order, when the summarizer cannot be reached.
    fn backup_summarizers(&self) -> Vec<BackupSummarizer> {
        Vec::new()
    }

    /// The model of the owner's own that `choice` is. What a project's files say of models has no part in it.
    fn own_model(
        &self,
        choice: &servo_agent_sdk::OwnChoice,
    ) -> Result<crate::own_model::OwnServed> {
        let _ = choice;
        Err(Error::Invalid("this host has no models to ask".to_owned()))
    }

    /// The Servo home, when the host has one.
    fn home(&self) -> Option<PathBuf> {
        None
    }

    /// The context window of the model [`resolve_summarizer`](Self::resolve_summarizer)
    /// asks, in tokens, when it is known.
    fn summarizer_window(&self) -> Option<u64> {
        None
    }
}

/// A backup of the summarizer: its name as `provider/model`, and what serves it.
pub type BackupSummarizer = (String, Result<ResolvedProvider>);

/// What the models a session is offered depend on.
#[derive(Clone, Debug, Default)]
pub struct OffersAsked {
    /// The model it asks now, as `provider/model`.
    pub current: String,
    /// The effort level last chosen for each model, by the same name.
    pub efforts: BTreeMap<String, ReasoningEffort>,
    /// About how many tokens its conversation holds.
    pub conversation_tokens: u64,
    /// Whether to ask every provider for its list again.
    pub refresh: bool,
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
    /// Those that the session has only while an automation's run is at work in it.
    pub run_commands: Vec<RegisteredCommand>,
    /// Those that the session has once they are there.
    pub later_commands: Vec<RegisteredCommand>,
    /// A dispatcher to adopt when the session had none and now hosts commands.
    pub dispatcher: Option<Arc<Dispatcher>>,
    /// Rebuilt slash commands for the active surface.
    pub slash_commands: Vec<Arc<SlashCommandEntry>>,
    /// What a message can name after an `@` besides files.
    pub name_sources: Vec<Arc<dyn NameSource>>,
    /// What plugins give a conversation to begin with.
    pub opening_texts: Vec<Arc<dyn OpeningText>>,
    /// Who answers approval requests from now on, when the reloaded config says
    /// differently from what the session started with.
    pub approval: Option<ApprovalReport>,
    /// The rules the reloaded config sets. `None` for a session that follows its
    /// parent's.
    pub permissions: Option<crate::config::PermissionsConfig>,
    /// Where the reviewer of the permission mode `auto` comes from. `None` for a session
    /// that follows its parent's.
    pub review: Option<crate::review::ReviewSource>,
    /// What the host would have warned about had it started a session on what it
    /// rebuilt.
    pub warnings: Vec<Warning>,
    /// The [`warnings`](Self::warnings) that say a setting is ignored.
    pub ignored: Vec<Warning>,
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

/// A rebuilt prompt and reasoning effort, checked and ready to be recorded.
struct StagedReload {
    /// Whether the rebuilt prompt takes the place of the one in force.
    replaces: bool,
    /// The prompt the session goes on with.
    prompt_sha256: Sha256Hex,
    prompt_blob: BlobRef,
    /// The level chosen with `/effort`.
    chosen: Option<ReasoningEffort>,
    /// What of it the reloaded model keeps.
    retained: Option<ReasoningEffort>,
    /// Whether the reload clears it.
    withdrawn: bool,
    /// The dispatcher's next command table, when the session has a dispatcher.
    prepared: Option<PreparedCommands>,
}

/// What a reload answers with, before its warnings are added.
fn reload_report(
    refresh: &mut SessionRefresh,
    prompt_sha256: &Sha256Hex,
    prompt_blob: &BlobRef,
) -> ReloadReport {
    let slash_commands = refresh
        .slash_commands
        .iter()
        .map(|command| command.name().to_owned())
        .collect();
    ReloadReport::new(prompt_sha256.clone(), prompt_blob.clone())
        .with_plugins(refresh.plugins.clone())
        .with_slash_commands(slash_commands)
        .with_warnings(std::mem::take(&mut refresh.warnings))
        .with_attention(std::mem::take(&mut refresh.ignored))
}

/// What a reload changed about how commands are confined, which a config edit
/// can do without the person at the session having asked for it.
fn confinement_changes(before: &SandboxPosture, after: &SandboxPosture) -> Vec<Warning> {
    let mut changes = Vec::new();
    if before.executor != after.executor {
        changes.push(Warning::new(
            format!(
                "the sandbox executor changed from {} to {}",
                before.executor, after.executor
            ),
            "set sandbox.executor in config back to the intended executor and reload the session",
        ));
    }
    if before.network != after.network {
        changes.push(Warning::new(
            format!(
                "the sandbox network policy changed from {} to {}",
                policy_line(&before.network),
                policy_line(&after.network)
            ),
            "set sandbox.network in config to the intended policy and reload the session",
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

/// What config says about permissions, read again by itself.
#[derive(Debug)]
pub struct RefreshedPermissions {
    pub rules: crate::config::PermissionsConfig,
    /// Where the reviewer of the permission mode `auto` comes from.
    pub review: crate::review::ReviewSource,
}

/// Rebuilds the host-owned parts of a session for an explicit reload.
pub trait SessionRefresher: Send + Sync {
    /// Re-read config and environment and build everything `settings` still names.
    fn refresh(&self, settings: &SessionSettings) -> Result<SessionRefresh>;

    /// Re-read only what config says about permissions, for a session that asks `model`
    /// and cannot take the rest before its turn ends. `None` when it follows its parent's.
    ///
    /// It fails where a refresh would, for a config that does not load.
    fn permissions(&self, model: &str) -> Result<Option<RefreshedPermissions>> {
        let _ = model;
        Ok(None)
    }

    /// The settings of `plugin` as config has them now.
    fn plugin_settings(&self, plugin: &str) -> Result<serde_json::Map<String, serde_json::Value>> {
        let _ = plugin;
        Err(Error::Other(
            "this session cannot read the config".to_owned(),
        ))
    }

    /// Write settings of `plugin` to the user config, and say which file that is.
    fn save_plugin_settings(
        &self,
        plugin: &str,
        settings: &[(Vec<String>, serde_json::Value)],
    ) -> Result<PathBuf> {
        let _ = (plugin, settings);
        Err(Error::Other(
            "this session cannot change the config".to_owned(),
        ))
    }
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
    /// The automation that starts it, when one does.
    pub automation: Option<AutomationRun>,
    /// What a plugin opens it for, when one does.
    pub purpose: Option<String>,
    /// The session whose handoff its first message is.
    pub handed_off_from: Option<SessionId>,
    /// Where the session was started.
    pub source: Option<SessionSource>,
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
    record: Mutex<Vec<CommittedPayload>>,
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
    /// The key of another session's prompt cache this one shares, where it was
    /// forked from that session or started by it.
    cache_key: Mutex<Option<String>>,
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
                cache_key: Mutex::default(),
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
                cache_key: Mutex::default(),
            }),
        }
    }

    fn of(records: Vec<CommittedPayload>, written: bool) -> Self {
        Self {
            state: Arc::new(IdentityState {
                record: Mutex::new(records),
                written: AtomicBool::new(written),
                settling: Mutex::new(()),
                cache_key: Mutex::default(),
            }),
        }
    }

    /// Say what `session.created` will be.
    ///
    /// The session rewrites this when something it describes changes before the
    /// record is written, so the handle it shares with a command sees the same
    /// answer the session would have written itself.
    pub(crate) fn seal(&self, records: Vec<CommittedPayload>) {
        *self
            .state
            .record
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = records;
    }

    /// The prompt cache this session shares, when it is not its own.
    pub(crate) fn cache_key(&self) -> Option<String> {
        self.state
            .cache_key
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn share_cache(&self, key: Option<String>) {
        *self
            .state
            .cache_key
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = key;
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

    /// Do `work` with no other record that waits for the identity written meanwhile.
    pub(crate) fn in_order(&self, work: impl FnOnce()) {
        let _settling = self.settling();
        work();
    }

    /// Whether the log holds the session's identity.
    #[must_use]
    pub fn written(&self) -> bool {
        self.state.written.load(Ordering::SeqCst)
    }

    /// The automation that started the session, while the process that it was started in runs.
    pub(crate) fn automation(&self) -> Option<AutomationRun> {
        let record = self.state.record.lock();
        let record = record.unwrap_or_else(std::sync::PoisonError::into_inner);
        record.iter().find_map(|payload| match payload {
            CommittedPayload::SessionCreated { automation, .. } => automation.clone(),
            _ => None,
        })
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
    /// Where an agent's questions wait, and what its call is named there.
    above: Option<(Arc<Approvals>, CallId)>,
}

impl Drop for QuestionCleanup {
    fn drop(&mut self) {
        self.owner.cancel_questions_for_call(&self.call_id);
        if let Some((owner, call_id)) = &self.above {
            owner.cancel_questions_for_call(call_id);
        }
    }
}

/// What the log of the session above calls `call_id`, a call of `agent`. Providers name calls
/// alike, so the bare name could be one of that session's own.
pub(crate) fn call_of(agent: &AskingAgent, call_id: &CallId) -> CallId {
    CallId::new(format!("{}/{call_id}", agent.id))
}

/// What the model is told when a turn goes on after a reply of its that broke off.
const BROKEN_OFF: &str =
    "The connection failed before your last reply was complete. Go on from where it stopped.";

/// Who supplied the input a turn runs.
///
/// A person's turn is a user message, with `UserMessage` hooks and title
/// derivation. A turn the harness wakes itself for carries a developer message
/// instead: the model reads it as conversation, but it is not someone typing.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum TurnOrigin {
    User {
        /// When they sent it, if the task that drives the session took it from them.
        sent: Option<Moment>,
        /// What the log says it waited as, if it does.
        queue_id: Option<QueueId>,
        /// Why nobody could read the provider's key, if it waited for that.
        refused: Option<Error>,
        /// What they named in it.
        names: Box<Names>,
        /// Where it came from, when these are not the owner's words.
        from: Option<String>,
        /// What they typed, when the message holds more than that.
        typed: Option<Box<str>>,
        /// What of it came from the keyboard.
        keyed: Vec<Range<usize>>,
    },
    Developer {
        trigger: Option<WakeTrigger>,
    },
    /// What the session's agents answered, read from its mail.
    Mail,
    /// Nothing: it goes on with the turn before it, which failed.
    Retry,
}

impl TurnOrigin {
    /// What the log says the turn's message waited as, if it did.
    fn queue_id(&self) -> Option<&QueueId> {
        match self {
            Self::User { queue_id, .. } => queue_id.as_ref(),
            Self::Developer { .. } | Self::Mail | Self::Retry => None,
        }
    }

    /// Where the turn's message came from, if that is not the owner.
    fn from(&self) -> Option<&str> {
        match self {
            Self::User { from, .. } => from.as_deref(),
            Self::Developer { .. } | Self::Mail | Self::Retry => None,
        }
    }

    /// Why the provider cannot be prepared, when that was found out before the turn.
    fn refused(&self) -> Option<Error> {
        match self {
            Self::User { refused, .. } => refused.clone(),
            Self::Developer { .. } | Self::Mail | Self::Retry => None,
        }
    }
}

/// What a person typed for a message.
struct Typed {
    text: String,
    /// What of it came from the keyboard.
    keyed: Vec<Range<usize>>,
    /// Whether the message is a handoff, which a model wrote.
    drafted: bool,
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
    /// What decides whether a command may run, shared with every session this one
    /// starts and with the handle the owner changes it through.
    permissions: Arc<Permissions>,
    /// What the log this session was opened from says the owner chose for it.
    remembered: Remembered,
    /// The events of that log which reviews go by, until permissions are set.
    past: Vec<servo_agent_sdk::Event>,
    /// Timeout clocks of the model calls currently running, shared with the
    /// dispatcher so a question can pause one.
    call_clocks: Arc<CallClocks>,
    /// Whether a person is attached to answer model questions this session.
    owner_questions: bool,
    settings: SessionSettings,
    prompt: Prompt,
    prompt_sha256: Sha256Hex,
    /// What the model knows of the prompt, and what the prompt would say now.
    standing: StandingPrompt,
    provider: Arc<dyn Provider>,
    /// The model the owner chose, while the session is on a backup of it.
    main_model: Option<ModelChoice>,
    shell: Shell,
    /// What each named shell left for its next command. In memory only, since an
    /// exported variable can be a secret.
    shells: NamedShells,
    emitter: Emitter,
    transcript: Transcript,
    /// The bytes of every attachment the open turn has sent or read back, by blob,
    /// so a round that cites one does not read the store again.
    ///
    /// Let go of when the turn ends, and read back in the next turn that cites them,
    /// so a session that waits holds none. One with no store to read them from holds
    /// them for its life.
    media: Mutex<Media>,
    /// The session's hooks, in run order, with the session they run in.
    hooks: HookChain,
    /// The host boundary that scrubs secrets before anything is stored, shown,
    /// or sent to the model. Inert until a caller installs one.
    redaction: RedactionBoundary,
    /// Where the names in a message are looked up.
    names: names::Lookup,
    /// The record that names this session, and the latch that says it is written.
    ///
    /// Shared with the handle a command spawns children through, because a child
    /// can be started before this session's first turn: whichever of the two
    /// speaks first writes it, and the other finds it written.
    identity: Identity,
    /// Where the session is in its `session.start`/`session.end` lifecycle.
    phase: SessionPhase,
    /// What announces this session: startup, resume, or reload.
    announce_source: &'static str,
    /// Why the running turn was cancelled: 0 turn, 1 session end.
    cancel_source: Arc<std::sync::atomic::AtomicU8>,
    /// The selector a child session inherits, when a surface installed one.
    selector: Option<ModelSelector>,
    /// Per-model reasoning effort memory and the selector a surface reads it through.
    reasoning: ReasoningMemory,
    /// The replies whose thinking can be sent back.
    thinking: Arc<Mutex<ThinkingMemory>>,
    /// The replies with thinking a model switch was sending, when its preview
    /// kept all of them and the first request to the new model still has to
    /// check after hooks.
    thinking_switch: Mutex<Option<BTreeSet<Sha256Hex>>>,
    /// The counter turns and messages are numbered from, shared with the task
    /// that drives this session so a turn can be named before it runs.
    ids: Ids,
    /// Turn-scoped state and the steering inbox.
    turn: TurnState,
    /// The run it is held to, while that goes on.
    run: Option<run::Run>,
    run_at_work: RunAtWork,
    /// Whether the spend limits of a run that is over still hold.
    run_limits: bool,
    /// What the model is to read with the first message, and the name of where that is from.
    beside_first: Vec<(String, String)>,
    /// What the model is told of the run that begins with the next message.
    run_note: Option<String>,
    /// What `session_start` handlers gave the model, until the next message is recorded.
    start_texts: Vec<HookText>,
    openings: opening::Openings,
    /// Where it sits in its tree, with the agents it started and its mail.
    place: Place,
    /// The host-selected context policy shaping the messages each round sends.
    context_policy: Arc<dyn ContextPolicy>,
    /// Where this session publishes its context for the handle a command runs
    /// with, when the host shared one.
    context_share: Option<SharedContext>,
    /// What a line of a plugin runs with. The shared context finds it here, and no
    /// longer than there is a session.
    lines: Option<Arc<LineHost>>,
    /// Who can say what changed in the files. Empty without a plugin that does.
    change_sources: ChangeSources,
    /// Who can say what was spent. Empty without a plugin that keeps count.
    spending_sources: SpendingSources,
    /// The usage the last reply that counted its input reported: the size of the
    /// context, and what hooks read. Unknown until the first reply lands, unless
    /// a resume finds a reading in the log that still stands.
    last_usage: Option<servo_agent_sdk::Usage>,
    /// What decides how long the provider's cache is asked to keep the next request.
    last_request: Mutex<LastRequest>,
    /// How many context edits the request behind `last_usage` carried.
    measured_edits: usize,
    /// Whether the endpoint's last answer refused a request for being longer
    /// than the model's window. Set when that failure ends a turn, replaced by
    /// the next answer from the endpoint, and not read back from the log on a
    /// resume. See [`Session::set_rejected_for_length`].
    rejected_for_length: bool,
    /// Whether the model is offered no tool. See [`Session::disable_tools`].
    tools_disabled: bool,
    /// The tools another session offers, where this one asks the way that one does.
    tools_copied: Option<Vec<ToolDefinition>>,
    /// Whether every call the model makes is refused. See [`Session::refuse_tools`].
    tools_refused: bool,
    /// Whether every request asks for no `response_format`. See
    /// [`Session::omit_response_format`].
    response_format_omitted: bool,
    /// The served models this session has already named in a `served_model`
    /// warning, so a gateway that always answers with the same alias says so once.
    /// In memory only: a resume names an alias again.
    served_models_noted: BTreeSet<String>,
    /// The last non-empty `system_fingerprint` an endpoint reported, which the
    /// next reply's is compared with. Forgotten by a model switch and a reload,
    /// and not read back from the log on a resume.
    last_fingerprint: Option<String>,
    /// The models a session said once that nothing lists the levels of.
    effort_noted: Mutex<BTreeSet<ModelKey>>,
    /// The level to go back to when the endpoint rejects the one chosen since. It
    /// is there from the choice until a request with it is answered.
    untried_effort: Option<Option<ReasoningEffort>>,
    /// The fingerprints a change to has already been reported, so a gateway that
    /// alternates between backends is not reported on every reply.
    fingerprints_noted: BTreeSet<String>,
    /// Told once the running turn's start is in the log, or with why it could
    /// not be. A driver installs it before a turn so the send that opens it is
    /// answered only after `turn.started` is recorded.
    turn_started: Mutex<Option<TurnStartedHook>>,
    /// The host's explicit reload entry point, when one was installed.
    refresher: Option<Arc<dyn SessionRefresher>>,
    /// Whether the first message of this session is sent to the summarizer for a
    /// title. See [`Session::set_auto_title`].
    auto_title: bool,
    /// What the first commit writes besides what the settings say.
    beside_identity: Vec<CommittedPayload>,
    /// The best-effort title request started for the first message, kept so a
    /// session that ends or drops first cancels it before the emitter is released.
    title_task: Option<tokio::task::JoinHandle<()>>,
    /// Where what this session used is recorded, when it is a copy that answers a side
    /// question of another one.
    beside: Option<(Meter, &'static str)>,
    /// What a copy of this session is built from, published for the handle that
    /// has to make one while a turn holds the session.
    aside: AsideSeed,
    /// The messages that waited when the session was last open.
    left: Left,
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

/// Save what the session used beside its log, while it still holds the lock, or
/// discard an old summary when the log failed.
fn save_session_usage(emitter: &Emitter, dir: Option<&std::path::Path>) {
    let Some(dir) = dir else {
        return;
    };
    if emitter.failure().is_some() {
        crate::store::discard_usage(dir);
    } else {
        let _ = crate::store::save_usage(dir);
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
        let mut session = Self::unannounced(settings, prompt, provider, shell, emitter, false);
        if let Some(effort) = &session.settings.reasoning_effort {
            let key = (
                session.settings.provider.clone(),
                session.settings.model.clone(),
            );
            session
                .reasoning
                .insert(key, session.settings.api.clone(), effort.clone());
        }
        session.wire();
        session
    }

    /// The last step of every constructor: what needs the session as it is going to be,
    /// with its ids and its settings in place. It is one list so that a session that is
    /// started and one that is resumed cannot come to differ in it.
    fn wire(&mut self) {
        self.install_elicitation();
        self.set_permissions(Arc::default());
        self.publish_aside();
    }

    /// A session nothing has been said to yet. `written` says whether the log
    /// already holds the records that name it.
    fn unannounced(
        settings: SessionSettings,
        prompt: Prompt,
        provider: Arc<dyn Provider>,
        mut shell: Shell,
        emitter: Emitter,
        written: bool,
    ) -> Self {
        let place = Place::default();
        shell.lent_by(place.tree.attached_env());
        let prompt_sha256 = sha256_hex(prompt.text().as_bytes());
        let identity = Identity::of(vec![identity_of(&settings, &prompt)], written);
        Self {
            hooks: chain_for(&settings, &shell, emitter.clone()),
            approvals: Arc::default(),
            permissions: Arc::default(),
            past: Vec::new(),
            remembered: Remembered::default(),
            call_clocks: Arc::default(),
            owner_questions: false,
            redaction: RedactionBoundary::default(),
            names: names::Lookup::of(names::Folder {
                root: PathBuf::from(&settings.cwd),
                protected: shell.posture().protected_paths,
            }),
            settings,
            standing: StandingPrompt::of(&prompt),
            prompt,
            prompt_sha256,
            provider,
            main_model: None,
            shell,
            shells: NamedShells::default(),
            emitter,
            transcript: Transcript::new(),
            media: Mutex::new(Media::default()),
            identity,
            phase: SessionPhase::Unannounced,
            announce_source: "startup",
            cancel_source: Arc::new(std::sync::atomic::AtomicU8::new(0)),
            selector: None,
            reasoning: ReasoningMemory::new(),
            thinking: Arc::default(),
            thinking_switch: Mutex::default(),
            ids: Ids::new(),
            turn: TurnState::new(),
            start_texts: Vec::new(),
            openings: opening::Openings::default(),
            run: None,
            run_at_work: RunAtWork::default(),
            run_limits: false,
            beside_first: Vec::new(),
            run_note: None,
            place,
            context_policy: Arc::new(IdentityContextPolicy),
            context_share: None,
            lines: None,
            change_sources: ChangeSources::default(),
            spending_sources: SpendingSources::default(),
            last_usage: None,
            last_request: Mutex::default(),
            measured_edits: 0,
            rejected_for_length: false,
            tools_disabled: false,
            tools_copied: None,
            tools_refused: false,
            response_format_omitted: false,
            served_models_noted: BTreeSet::new(),
            last_fingerprint: None,
            effort_noted: Mutex::default(),
            untried_effort: None,
            fingerprints_noted: BTreeSet::new(),
            turn_started: Mutex::new(None),
            refresher: None,
            auto_title: false,
            beside_identity: Vec::new(),
            title_task: None,
            beside: None,
            aside: AsideSeed::default(),
            left: Left::default(),
        }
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

        let mut transcript = Transcript::from_events_ref(log.events.iter());
        let recorded = transcript.session().cloned();
        let Reopened {
            prompt,
            layout,
            cold,
            standing,
        } = StandingPrompt::reopen(
            prompt,
            &log.events,
            recorded.as_ref(),
            &settings,
            provider.known_encoder_version(),
        );
        let prompt_sha256 = sha256_hex(prompt.text().as_bytes());
        let (model, provider_name) = restated_choice(recorded.as_ref(), &settings);
        // The target the stored conversation last asked, when this resume
        // changes it, and the dialect and encoder version its last request used.
        let previous = (model.is_some() || provider_name.is_some())
            .then(|| {
                let info = recorded.as_ref()?;
                let (encoder_version, dialect) = log
                    .events
                    .iter()
                    .rev()
                    .find_map(|event| match &event.payload {
                        EventPayload::ModelRequest {
                            api,
                            provider,
                            model,
                            encoder_version,
                            dialect,
                            ..
                        } if api == &info.api
                            && provider == &info.provider
                            && model == &info.model =>
                        {
                            Some((*encoder_version, *dialect))
                        }
                        _ => None,
                    })
                    .unwrap_or((provider.encoder_version(), settings.reasoning.dialect));
                Some((info.clone(), encoder_version, dialect))
            })
            .flatten();
        // This resume's own switch is a model change too, and its record is not
        // in `log`.
        let measured = (model.is_none() && provider_name.is_none())
            .then(|| standing_usage(&log.events))
            .flatten();
        let mut reasoning = ReasoningMemory::from_events(&log.events);
        let effort = reasoning.resume(
            &mut settings,
            recorded
                .as_ref()
                .and_then(|info| info.reasoning_effort.as_ref()),
        );
        let cache_note = (settings.reasoning.caching != CacheMode::None)
            .then(|| cache_reset_note(&cold))
            .flatten();
        emitter.commit(CommittedPayload::SessionResumed {
            schema_version: servo_agent_sdk::EVENT_SCHEMA_VERSION,
            recovered_events: recovery.last_seq + recovery.repair.len() as u64,
            dropped_bytes,
            servo_version: settings.servo_version.clone(),
            system_prompt_sha256: prompt_sha256.clone(),
            system_prompt_blob: blob_ref(&prompt_sha256),
            system_prompt_layout: layout,
            model,
            provider: provider_name,
            reasoning_effort: effort.restated,
        });
        if effort.changed {
            emitter.commit(CommittedPayload::ReasoningChanged {
                reasoning_effort: effort.retained,
            });
        }
        if let Some(message) = cache_note {
            emitter.commit(CommittedPayload::Warning {
                code: "prompt_cache".to_owned(),
                message,
                hint: Some(CACHE_RESET_HINT.to_owned()),
            });
        }

        Self::settle_leftovers(
            &emitter,
            &mut shell,
            &settings.session_id,
            &left_behind,
            &descendants,
        );

        // The repairs are committed payloads that were never logged, so they
        // fold directly after the log without another clock read to stamp them.
        for payload in &recovery.repair {
            transcript.apply(&EventPayload::from(payload.clone()));
        }

        let mut session = Self::unannounced(settings, prompt, provider, shell, emitter, true);
        session.announce_source = "resume";
        session.standing = standing;
        session.reasoning = reasoning;
        session.thinking = Arc::new(Mutex::new(ThinkingMemory::from_events(&log.events)));
        session.ids = Ids::starting(recovery.last_counter + 1);
        session.last_usage = measured.map(|(usage, _)| usage);
        session.last_request = Mutex::new(LastRequest::of(&log.events));
        session.measured_edits = measured.map_or(0, |(_, edits)| edits);
        session.transcript = transcript;
        // A fork's log starts as a copy, so it goes on in the cache it was cut from.
        session
            .identity
            .share_cache(recorded_cache_key(&log.events));
        session.remembered = Remembered::from_events(&log.events);
        session.left = Left::by(&log.events);
        if let Some(blobs) = &session.settings.blobs {
            session.left.measure(blobs.as_ref());
        }
        session.wire();
        // After the permissions above, which are only there until the caller sets the
        // session's own: those are the ones that read what was done before.
        session.past = log
            .events
            .iter()
            .filter(|event| History::reads(&event.payload))
            .cloned()
            .collect();
        if let Some((old, encoder_version, dialect)) = previous {
            let old_request = session.preview_request(dialect);
            let new_request = session.preview_request(session.settings.reasoning.dialect);
            let new_encoder_version = session.provider.encoder_version();
            let switch = session.switch_thinking(
                &old_request,
                &Recipient {
                    api: &old.api,
                    provider: &old.provider,
                    model: &old.model,
                    encoder_version,
                },
                &new_request,
                &Recipient {
                    api: &session.settings.api,
                    provider: &session.settings.provider,
                    model: &session.settings.model,
                    encoder_version: new_encoder_version,
                },
            );
            match switch {
                Some(Switch::LeavesOut) => session
                    .warn_thinking_left_out(&session.settings.provider, &session.settings.model),
                Some(Switch::Pending(old)) => {
                    *session
                        .thinking_switch
                        .lock()
                        .expect("no holder of the thinking switch panics") = Some(old);
                }
                _ => {}
            }
        }
        session
    }

    /// The messages that waited when the session was last open, for whoever keeps its
    /// queue now.
    pub(crate) fn left(&mut self) -> &mut Left {
        &mut self.left
    }

    /// Record what the previous process left running, and take over the
    /// background jobs already reconciled for this session.
    fn settle_leftovers(
        emitter: &Emitter,
        shell: &mut Shell,
        id: &SessionId,
        left_behind: &[Reaped],
        descendants: &[crate::recover::Descendant],
    ) {
        // A record can only belong to the call the log says was running, and the
        // group it named is a fact the transcript would otherwise lose: the
        // interrupted result claims nothing about the shell.
        record_reaped(emitter, left_behind, None);
        // The sessions below this one are written here and nowhere above them: the
        // resumed session's log is the one the person and the model read, and a
        // middle level does not repeat what a grandchild left.
        record_descendants(emitter, descendants);
        let handoff = Self::take_background_handoff(id);
        let background = match &handoff {
            Some((_, reconciliation)) => reconciliation.clone(),
            None => shell
                .background()
                .map(|service| service.reconcile())
                .unwrap_or_default(),
        };
        report_background(emitter, &background);
        if let Some((service, _)) = handoff {
            shell.adopt_background(Some(Arc::clone(&service)));
            ADOPTED_BACKGROUNDS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(id.clone(), Arc::downgrade(&service));
        }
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

    /// Sit at `place`, which the session's [`Hosting`](crate::Hosting) names too.
    pub fn join(&mut self, place: Place) {
        if let Some(background) = self.shell.background() {
            background.set_agents(place.agents.clone());
        }
        self.hooks.set_spending(Arc::new(SessionSpending::new(
            place.tree.clone(),
            self.settings.session_id.clone(),
        )));
        self.shell.lent_by(place.tree.attached_env());
        if let Some(room) = place.tree.room() {
            self.hooks.set_room(Arc::clone(&room));
            self.shell.set_room(room);
        }
        self.place = place;
        self.publish_aside();
    }

    /// Where what this session's own requests used is recorded.
    fn meter(&self) -> Meter {
        Meter::new(
            self.emitter.clone(),
            self.place.tree.clone(),
            self.settings.session_id.clone(),
        )
    }

    /// Record what is used from here on with `meter`, that of the session whose side
    /// question this one answers, as used for `purpose`.
    pub(crate) fn answer_beside(&mut self, meter: Meter, purpose: &'static str) {
        self.beside = Some((meter, purpose));
    }

    /// How many sessions sit above this one.
    pub(crate) fn depth(&self) -> u8 {
        self.settings.depth
    }

    /// Where the session sits.
    pub(crate) fn place(&self) -> &Place {
        &self.place
    }

    /// The agents this session started, and its mail.
    pub(crate) fn agents(&self) -> &AgentTable {
        &self.place.agents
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

    /// The request this session would build now for a model with `dialect`,
    /// before hooks and without a live round.
    ///
    /// A model switch compares what goes back under the old target with what
    /// goes back under the new one using this, so the notice does not depend on
    /// building or encoding a request the person never sends.
    fn preview_request(&self, dialect: servo_agent_sdk::Dialect) -> ModelRequest {
        let snapshot = self.context_snapshot();
        let mut request = ModelRequest::new(
            self.prompt.text().to_owned(),
            self.context_policy.view(&snapshot),
            self.request_tools(),
            serde_json::Map::new(),
            self.effective_effort().cloned(),
            false,
            Media::default(),
        );
        request.dialect = dialect;
        if let Some(pass) = self.redaction.pass() {
            pass.request(&mut request);
        }
        request
    }

    /// What a switch from the current target to `to` does to earlier thinking.
    fn switch_thinking(
        &self,
        old_request: &ModelRequest,
        old: &Recipient<'_>,
        new_request: &ModelRequest,
        new: &Recipient<'_>,
    ) -> Option<Switch> {
        self.thinking
            .lock()
            .expect("no holder of the memory panics")
            .switch(old_request, old, new_request, new)
            .ok()
    }

    /// Say once that earlier thinking is not being sent to the model now asked.
    fn warn_thinking_left_out(&self, provider: &str, model: &str) {
        self.emitter.commit(CommittedPayload::Warning {
            code: THINKING_WARNING.to_owned(),
            message: self.redaction.redact_text(&format!(
                "earlier thinking in this conversation is not being sent to provider {provider} \
                 model {model}; it stays in the log and is sent again if you switch back"
            )),
            hint: Some(
                "switch back to the model that wrote it to send that thinking again".to_owned(),
            ),
        });
    }

    /// Check the first request to a model reached by a switch whose preview kept
    /// all earlier thinking: a hook may have left some out after all.
    pub(super) fn check_thinking_switch(&self, request: &ModelRequest) {
        let Some(old) = self
            .thinking_switch
            .lock()
            .expect("no holder of the thinking switch panics")
            .take()
        else {
            return;
        };
        let to = Recipient {
            api: &self.settings.api,
            provider: &self.settings.provider,
            model: &self.settings.model,
            encoder_version: self.provider.encoder_version(),
        };
        // An edit since the switch, such as a compaction, takes thinking out for any
        // model, so only what the preview would still send counts.
        let preview = self.preview_request(self.settings.reasoning.dialect);
        let memory = self
            .thinking
            .lock()
            .expect("no holder of the memory panics");
        let kept = memory
            .sent_thinking(&preview, &to)
            .and_then(|sendable| {
                let sent = old.intersection(&sendable).cloned().collect();
                memory.keeps(request, &to, &sent)
            })
            .unwrap_or(false);
        drop(memory);
        if !kept {
            self.warn_thinking_left_out(&self.settings.provider, &self.settings.model);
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
            self.adopt_backup()?;
            return Ok(self.model_choice());
        };
        let hooks = self.ask_switch_hooks(&prepared, cancel).await?;
        self.commit_switch(prepared, &Cause::Owner)?;
        self.tell_switch_hooks(hooks, cancel).await;
        Ok(self.model_choice())
    }

    /// Make the backup model in use the main one, because the owner has chosen it.
    fn adopt_backup(&mut self) -> Result<()> {
        if self.main_model.is_none() {
            return Ok(());
        }
        let choice = self.model_choice();
        self.emitter
            .commit(backup::changed(&choice, &Cause::Owner, &choice));
        if let Some(error) = self.emitter.failure() {
            return Err(store_error(error));
        }
        self.main_model = None;
        Ok(())
    }

    /// Let the hooks refuse a switch before it is made.
    async fn ask_switch_hooks(
        &self,
        prepared: &PreparedModelSwitch,
        cancel: Option<&CancellationToken>,
    ) -> Result<SwitchHooks> {
        let started = self.identity.written();
        let from = serde_json::json!({
            "model": self.settings.model,
            "provider": self.settings.provider,
        });
        let to = serde_json::json!({
            "model": prepared.choice.model,
            "provider": prepared.choice.provider,
        });
        let reasoning_changed = prepared.effort_changed || prepared.withdrawn;
        let mut payload = HookPayload::new(HookPoint::PreModelSwitch);
        payload.from = Some(from.clone());
        payload.to = Some(to.clone());
        payload.reasoning_changed = Some(reasoning_changed);
        let verdict = if started {
            self.hooks.observe(payload, cancel).await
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
        Ok(SwitchHooks {
            started,
            from,
            to,
            reasoning_changed,
        })
    }

    /// Tell the hooks that a switch was made.
    async fn tell_switch_hooks(&self, hooks: SwitchHooks, cancel: Option<&CancellationToken>) {
        if !hooks.started {
            return;
        }
        let mut payload = HookPayload::new(HookPoint::PostModelSwitch);
        payload.from = Some(hooks.from);
        payload.to = Some(hooks.to);
        payload.reasoning_changed = Some(hooks.reasoning_changed);
        let _ = self.hooks.observe(payload, cancel).await;
    }

    /// Record a switch and make it.
    fn commit_switch(&mut self, prepared: PreparedModelSwitch, cause: &Cause) -> Result<()> {
        let started = self.identity.written();
        let left = self.model_choice();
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
        // What went back to the old model, compared with what the new one takes
        // before hooks. A switch whose preview keeps all of it is
        // checked again on the first request, after they have run.
        let old_request = self.preview_request(self.settings.reasoning.dialect);
        let new_request = self.preview_request(reasoning.dialect);
        let switch = self.switch_thinking(
            &old_request,
            &Recipient {
                api: &self.settings.api,
                provider: &self.settings.provider,
                model: &self.settings.model,
                encoder_version: self.provider.encoder_version(),
            },
            &new_request,
            &Recipient {
                api: &choice.api,
                provider: &choice.provider,
                model: &choice.model,
                encoder_version: provider.encoder_version(),
            },
        );
        self.redaction.add_seeds(redaction);
        // The check and the seal are one critical section with a commit of the
        // record: a commit landing between them would write the old model and
        // nothing would say the session switched, so this waits for it and then
        // writes the switch, or seals into a record the commit has not taken yet.
        {
            let identity = self.identity.clone();
            let _settling = identity.settling();
            if self.identity.written() {
                self.emitter.commit(backup::changed(&choice, cause, &left));
                if effort_changed || withdrawn {
                    self.emitter.commit(CommittedPayload::ReasoningChanged {
                        reasoning_effort: retained.clone(),
                    });
                }
                if started && matches!(switch, Some(Switch::LeavesOut)) {
                    self.warn_thinking_left_out(&choice.provider, &choice.model);
                }
                if let Some(error) = self.emitter.failure() {
                    return Err(store_error(error));
                }
            }
            if withdrawn {
                self.reasoning.remove(&target);
            }
            self.settings.model = choice.model.clone();
            self.settings.provider = choice.provider.clone();
            self.settings.api = choice.api.clone();
            self.settings.reasoning = reasoning;
            if effort_changed {
                self.settings.reasoning_effort = retained;
            }
            self.provider = provider;
            self.main_model = match cause {
                Cause::Owner => None,
                Cause::Backup(_) => {
                    let main = self.main_model.take().unwrap_or(left);
                    (main != choice).then_some(main)
                }
            };
            // Another model answers from another backend.
            self.last_fingerprint = None;
            self.untried_effort = None;
            // A switch before the first turn is part of what this session is, so the
            // record waiting to be written says the model it was switched to.
            self.identity.seal(self.identity_records());
        }
        *self
            .thinking_switch
            .lock()
            .expect("no holder of the thinking switch panics") = match switch {
            Some(Switch::Pending(old)) if started => Some(old),
            _ => None,
        };
        if let Some(selector) = &self.selector {
            selector.set(self.model_selector());
        }
        self.sync_reasoning();
        self.publish_aside();
        Ok(())
    }

    /// Resolve, validate, and detect a no-op switch without changing the session.
    fn prepare_model_switch(&self, spec: &str) -> Result<Option<PreparedModelSwitch>> {
        let providers = self.settings.providers.as_ref().ok_or_else(|| {
            Error::Other("this session cannot change model: it was started without one".to_owned())
        })?;
        let resolved = providers.resolve_with_redaction(spec)?;
        let (provider, choice, reasoning, _) = &resolved;
        if *choice == self.model_choice() {
            return Ok(None);
        }
        let target = (choice.provider.clone(), choice.model.clone());
        let remembered = self.reasoning.remembered(&target).cloned();
        let retained = remembered
            .clone()
            .filter(|effort| reasoning.supports(effort));
        if retained.is_none() {
            reasoning
                .check_default(&choice.provider, &choice.model)
                .map_err(|(problem, hint)| Error::Invalid(format!("{problem}; {hint}")))?;
        }
        if let Some(effort) = retained.as_ref().or(reasoning.default.as_ref()) {
            provider
                .accepts_reasoning_effort(effort)
                .map_err(|error| Error::Invalid(error.to_string()))?;
        }
        let withdrawn = remembered.is_some() && retained.is_none();
        Ok(Some(self.prepared_switch(resolved, retained, withdrawn)))
    }

    /// A switch to `resolved` with the effort `retained`. `withdrawn` says that the level
    /// remembered for the model is one it no longer takes.
    fn prepared_switch(
        &self,
        (provider, choice, reasoning, redaction): ResolvedProviderWithRedaction,
        retained: Option<ReasoningEffort>,
        withdrawn: bool,
    ) -> PreparedModelSwitch {
        PreparedModelSwitch {
            target: (choice.provider.clone(), choice.model.clone()),
            effort_changed: self.settings.reasoning_effort != retained,
            provider,
            choice,
            reasoning,
            redaction,
            retained,
            withdrawn,
        }
    }

    /// Who offers this session other models, and what that depends on.
    pub(crate) fn offers_asked(&self) -> Result<(Arc<dyn Providers>, OffersAsked)> {
        let providers = self.settings.providers.clone().ok_or_else(|| {
            Error::Other("this session cannot change model: it was started without one".to_owned())
        })?;
        let current = format!("{}/{}", self.settings.provider, self.settings.model);
        let mut efforts = self.reasoning.by_name();
        if let Some(effort) = &self.settings.reasoning_effort {
            efforts.insert(current.clone(), effort.clone());
        }
        let asked = OffersAsked {
            current,
            efforts,
            conversation_tokens: self.conversation_tokens(),
            refresh: false,
        };
        Ok((providers, asked))
    }

    /// About how many tokens a request carries now.
    fn conversation_tokens(&self) -> u64 {
        let snapshot = self.context_snapshot();
        // What a reply counted stands until an edit changes what is sent. After one, and
        // before the first reply, the size is worked out from what would be sent.
        let counted = self
            .last_usage
            .filter(|_| snapshot.edits.len() <= self.measured_edits);
        counted.map_or_else(
            || {
                let bytes: usize = self
                    .context_policy
                    .view(&snapshot)
                    .iter()
                    .filter_map(|message| serde_json::to_string(message).ok())
                    .map(|message| message.len())
                    .sum();
                estimate_tokens(bytes) + self.prompt.total_tokens()
            },
            |usage| usage.input_tokens,
        )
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
        ReasoningInfo::default()
            .with_effort(effort)
            .with_supported(supported)
            .with_source(
                self.settings
                    .reasoning
                    .efforts_source
                    .map(|source| source.as_str().to_owned()),
            )
    }

    /// The effort the next model request carries, if any.
    fn effective_effort(&self) -> Option<&ReasoningEffort> {
        self.settings
            .reasoning_effort
            .as_ref()
            .or(self.settings.reasoning.default.as_ref())
    }

    fn sync_reasoning(&self) {
        if let Some(selector) = self.reasoning.selector() {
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
            providers: self.settings.providers.clone(),
            context_policy: Arc::clone(&self.context_policy),
            redaction: self.redaction.clone(),
            tools_disabled: self.tools_disabled,
            tools: self.request_tools(),
            meter: self.meter(),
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

    /// Offer the model `tools`, word for word, in place of what this session's own
    /// settings and commands would have the tool say.
    pub(crate) fn copy_tools(&mut self, tools: Vec<ToolDefinition>) {
        self.tools_copied = Some(tools);
        self.publish_aside();
        self.publish_prompt();
    }

    /// Whether the last turn's final reply stopped at the output token limit.
    #[must_use]
    pub fn last_reply_truncated(&self) -> bool {
        self.turn.last_reply_truncated
    }

    /// Whether the last turn's final reply was a refusal or was ended by the
    /// endpoint's content filter.
    #[must_use]
    pub fn last_reply_refused(&self) -> bool {
        self.turn.last_reply_refused
    }

    /// What the model said last in the last turn, when it said anything.
    pub(crate) fn last_reply(&self) -> Option<LastReply> {
        self.turn.last_reply.clone()
    }

    /// Hand the hooks the handle a command running in this session is given, so a
    /// hook can start a child or edit the context as a command can.
    pub fn set_session_handle(&mut self, handle: Arc<dyn servo_agent_sdk::SessionOps>) {
        self.hooks.set_session_handle(handle);
    }

    /// The reentrant hook runner this session's chain exposes to its command handle.
    #[must_use]
    pub fn hook_runner(&self) -> Arc<dyn servo_agent_sdk::HookRunner> {
        self.hooks.runner()
    }

    /// The cell this session publishes into, once it has been handed one.
    pub(crate) fn shared_context(&self) -> Option<SharedContext> {
        self.context_share.clone()
    }

    /// Hand the session the cell a command's handle reads its context from.
    pub fn share_context(&mut self, shared: &SharedContext) {
        self.context_share = Some(shared.clone());
        self.sync_context();
        self.publish_prompt();
        self.publish_lines();
    }

    /// Publish what a line of a plugin is held to and runs with, and where it runs.
    fn publish_lines(&mut self) {
        self.publish_surroundings();
        let Some(shared) = &self.context_share else {
            return;
        };
        let (executor, env) = self.shell.confinement();
        let lines = Arc::new(LineHost {
            gate: self.gate(),
            executor,
            env,
            program: self.shell.program().to_owned(),
            guard_dir: self.shell.settings().guard_dir.clone(),
            offline: Arc::clone(&self.place.offline),
        });
        shared.set_lines(&lines);
        self.lines = Some(lines);
    }

    /// Publish where a line of the session runs. Called when the cell is shared and
    /// whenever what decides about a line is put in place anew.
    fn publish_surroundings(&self) {
        if let Some(shared) = &self.context_share {
            shared.set_surroundings(self.surroundings(None, None));
        }
    }

    /// Hand the session the sources that its handle asks what changed in the files.
    pub fn share_change_sources(&mut self, sources: &ChangeSources) {
        self.change_sources = sources.clone();
    }

    /// The sources this session was handed.
    pub(crate) fn change_sources(&self) -> ChangeSources {
        self.change_sources.clone()
    }

    /// Hand the session the sources that its handle asks what was spent.
    pub fn share_spending_sources(&mut self, sources: &SpendingSources) {
        self.spending_sources = sources.clone();
    }

    /// The sources of what was spent that this session was handed.
    pub(crate) fn spending_sources(&self) -> SpendingSources {
        self.spending_sources.clone()
    }

    /// Publish the prompt the next request carries and what it costs, for a surface
    /// that shows it. Called when the cell is shared and whenever the prompt or the
    /// tools it travels with change, because the cell is read while a turn runs and
    /// the session cannot be asked then.
    fn publish_prompt(&self) {
        let Some(shared) = &self.context_share else {
            return;
        };
        let definitions = self.request_tools();
        let tools: Vec<PromptSize> = definitions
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
        let shown = match self.redaction.pass() {
            Some(pass) => self.prompt.rewritten(|text| {
                pass.text(text);
            }),
            None => self.prompt.clone(),
        };
        report.text = shown.text().to_owned();
        report.sections = shown.sections().to_vec();
        report.contributions = self
            .prompt
            .sizes()
            .iter()
            .map(|size| PromptSize::new(size.id.clone(), size.bytes, size.tokens))
            .collect();
        report.tools = tools;
        report.definitions = definitions;
        report.total_tokens = self.prompt.total_tokens();
        report.base_tokens = self.prompt.base_tokens();
        report.base_budget_tokens = BASE_PROMPT_MAX_TOKENS;
        report.system_prompt_warn_limit = self.prompt.system_prompt_warn_limit();
        report.warning = self.prompt.budget_warning();
        report.warning_hint = report
            .warning
            .as_ref()
            .map(|_| crate::SYSTEM_PROMPT_WARN_HINT.to_owned());
        shared.set_prompt(report);
    }

    /// The tool definitions a request carries before a hook has had its say: the
    /// `bash` tool, or none for a session started without tools.
    fn request_tools(&self) -> Vec<ToolDefinition> {
        if self.tools_disabled {
            Vec::new()
        } else if let Some(tools) = &self.tools_copied {
            tools.clone()
        } else {
            let settings = self.shell.settings();
            let seconds = applied_timeout(None, settings.default_timeout_s, settings.max_timeout_s);
            ToolDefinition::bash_with_timeout(if self.has_jobs() {
                DefaultTimeout::BecomesJob(seconds)
            } else {
                DefaultTimeout::Kills(seconds)
            })
        }
    }

    /// Tell the hooks the model and its window and publish the context a command
    /// can read, as the transcript stands now.
    fn sync_context(&self) {
        self.hooks.set_view(
            servo_agent_sdk::SessionView::default()
                .with_model(Some(servo_agent_sdk::ModelRef::new(
                    self.settings.provider.clone(),
                    self.settings.model.clone(),
                )))
                .with_api(Some(self.settings.api.clone()))
                .with_context_window(self.settings.reasoning.context_window)
                .with_last_usage(self.last_usage)
                .with_depth(self.settings.depth),
        );
        if let Some(shared) = &self.context_share {
            shared.sync_transcript(self.transcript.entries());
            shared.set(
                ContextInfo::default()
                    .with_entries(self.context_entries())
                    .with_last_input_tokens(self.last_usage.map(|usage| usage.input_tokens))
                    .with_limit(self.settings.reasoning.context_window)
                    .with_limit_source(
                        self.settings
                            .reasoning
                            .context_window_source
                            .map(|source| source.as_str().to_owned()),
                    )
                    .with_summarizer_limit(
                        self.settings
                            .providers
                            .as_ref()
                            .and_then(|providers| providers.summarizer_window()),
                    )
                    .with_prompt_cache(self.settings.reasoning.caching != CacheMode::None)
                    .with_rejected_for_length(self.rejected_for_length)
                    .with_measured_edits(self.measured_edits),
            );
            shared.set_summarizer(
                self.settings
                    .providers
                    .as_ref()
                    .map(|providers| Summarizer {
                        providers: Arc::clone(providers),
                        retry: self.settings.retry,
                    }),
            );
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
    /// size is counted into the assistant message that made the call. Reasoning is
    /// counted as the current model's endpoint is sent it.
    fn context_entries(&self) -> Vec<ContextEntry> {
        let sizes = crate::fold::sized(
            self.transcript
                .entries()
                .iter()
                .map(|entry| (entry.id.as_ref(), &entry.message)),
            &self.settings.api,
            self.settings.reasoning.dialect.reasoning_echo,
        );
        sizes
            .into_iter()
            .map(|size| {
                let steered = self.transcript.is_steered(&size.id);
                ContextEntry::new(size.id, size.role, size.bytes)
                    .with_steered(steered)
                    .with_tool_calls(size.tool_calls)
            })
            .collect()
    }

    /// Hand the session the selector a surface reads the reasoning effort from.
    pub fn share_reasoning(&mut self, selector: &ReasoningSelector) {
        selector.set(self.reasoning_info());
        self.reasoning.set_selector(Some(selector.clone()));
    }

    /// The selector this session uses now, for another handle on the same effort.
    #[must_use]
    pub fn shared_reasoning(&self) -> ReasoningSelector {
        self.reasoning.shared_selector(self.reasoning_info())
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
        let previous = self.settings.reasoning_effort.clone();
        self.put_reasoning(requested)?;
        self.untried_effort.get_or_insert(previous);
        Ok(self.reasoning_info())
    }

    /// Record `requested` as the explicit effort and use it from the next request.
    fn put_reasoning(&mut self, requested: Option<ReasoningEffort>) -> Result<()> {
        let identity = self.identity.clone();
        let _settling = identity.settling();
        if self.identity.written() {
            self.emitter.commit(CommittedPayload::ReasoningChanged {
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
        Ok(())
    }

    /// Give up the effort the endpoint has just rejected, so that the next turn does
    /// not fail the same way, and say where the level came from.
    ///
    /// The session goes back to the level it had before the one it rejected. A level
    /// that came with the model's configured default has none before it.
    fn give_up_rejected_effort(&mut self) -> Result<()> {
        let Some(rejected) = self.effective_effort().cloned() else {
            return Ok(());
        };
        let chosen = self.settings.reasoning_effort.is_some();
        if chosen {
            let before = self.untried_effort.take().flatten();
            self.put_reasoning(before.filter(|effort| *effort != rejected))?;
        }
        let now = self.effective_effort().cloned();
        let from = match (chosen, self.settings.reasoning.efforts_source) {
            (false, _) => "it is the model's default_reasoning_effort in your config".to_owned(),
            (true, Some(source)) => format!("it is one of the levels from {source}"),
            (true, None) => "nothing lists the levels this model takes".to_owned(),
        };
        let next = match &now {
            Some(now) if *now == rejected => "the next request asks for it again".to_owned(),
            Some(now) => format!("the next request asks for {now}"),
            None => "the next request asks for no level".to_owned(),
        };
        self.emitter.commit(CommittedPayload::Warning {
            code: EFFORT_WARNING.to_owned(),
            message: format!(
                "provider {} model {} rejected reasoning effort {rejected}; {from}; {next}",
                self.settings.provider, self.settings.model
            ),
            hint: Some(format!(
                "choose another level with /effort or --effort, or {REASONING_CAPABILITIES_HINT}"
            )),
        });
        Ok(())
    }

    /// Remember or clear the explicit effort for the model this session asks.
    fn remember_reasoning(&mut self, effort: &Option<ReasoningEffort>) {
        let key = (self.settings.provider.clone(), self.settings.model.clone());
        let api = self.settings.api.clone();
        self.reasoning.remember(key, api, effort);
    }

    /// What the first commit writes: `session.created` for the model in use,
    /// then, when levels were chosen on other models before the first message,
    /// the switches that replay them and the return to this one. `session.created`
    /// holds one level, so a resume would otherwise forget the rest. The name comes
    /// last, for a session that had one before it had a log.
    fn identity_records(&self) -> Vec<CommittedPayload> {
        let current = (self.settings.provider.clone(), self.settings.model.clone());
        let mut records = vec![identity_of(&self.settings, &self.prompt)];
        records.extend(self.reasoning.records(&self.settings, &current));
        records.extend(self.beside_identity.iter().cloned());
        records
    }

    /// Record that this session may not write to its project, which a resume
    /// reads back with [`recorded_read_only`].
    ///
    /// Only the record: what holds the session to it is its [`Place`] and its executor.
    pub fn record_read_only(&mut self) {
        self.record_beside_identity(CommittedPayload::SessionReadOnly {});
    }

    /// Record that `command` is all that this session can run, which a resume reads back with
    /// [`recorded_only_command`].
    ///
    /// Only the record: what holds the session to it is its [`Place`].
    pub fn record_only_command(&mut self, command: &str) {
        let command = command.to_owned();
        self.record_beside_identity(CommittedPayload::SessionOnlyCommand { command });
    }

    /// Give this session the name a person chose for it before its first message,
    /// which no generated title then replaces. Answers the name as it is shown.
    pub fn name(&mut self, name: &str) -> std::result::Result<String, NameRefusal> {
        let title = chosen_title(&self.redaction.redact_text(name))?;
        self.auto_title = false;
        self.record_beside_identity(CommittedPayload::SessionRenamed {
            title: title.clone(),
            generated: false,
        });
        Ok(title)
    }

    /// Write `record` right after the record that names the session, or now when the
    /// log already has that one.
    fn record_beside_identity(&mut self, record: CommittedPayload) {
        let identity = self.identity.clone();
        let _settling = identity.settling();
        if identity.written() {
            self.emitter.commit(record);
            return;
        }
        self.beside_identity.push(record);
        identity.seal(self.identity_records());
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

    /// Decide this session's commands by `permissions` from now on.
    ///
    /// The session it belongs to takes up what its own log remembers, and records
    /// what the owner chooses from here on. A session started by another is handed
    /// the one its parent has and must call [`Session::inherit_permissions`]
    /// instead.
    pub fn set_permissions(&mut self, permissions: Arc<Permissions>) {
        permissions.record_in(
            self.emitter.clone(),
            self.identity.clone(),
            self.redaction.clone(),
        );
        permissions.ask_at(self.desk());
        if self.owner_questions {
            permissions.take_questions();
        }
        self.follow_history(&permissions, true);
        permissions.restore(self.remembered.clone());
        let workspace = &self.shell.settings().workspace_root;
        permissions.work_in(permission::checkout_of(workspace, workspace));
        self.permissions = permissions;
        self.install_checkpoint();
    }

    /// Decide this session's commands by what the session that started it has,
    /// answers included. Nothing its own log says is taken up.
    pub fn inherit_permissions(&mut self, permissions: Arc<Permissions>) {
        self.follow_history(&permissions, false);
        self.permissions = permissions;
        self.install_checkpoint();
    }

    /// Tell `permissions` what this session does and did, for its reviews.
    fn follow_history(&mut self, permissions: &Permissions, owners: bool) {
        let past = std::mem::take(&mut self.past);
        permissions.follow(&self.settings.session_id, &self.emitter, &past, owners);
    }

    pub(crate) fn permissions(&self) -> Arc<Permissions> {
        Arc::clone(&self.permissions)
    }

    /// Hold what a script invokes, and what a job is given, to the same
    /// permissions as a line. Again on a reload, because all of it can change.
    fn install_checkpoint(&mut self) {
        self.publish_lines();
        let Some(dispatcher) = &self.settings.dispatcher else {
            return;
        };
        let checkpoint = Checkpoint {
            gate: self.gate(),
            around: self.surroundings(None, None),
            clocks: Arc::clone(&self.call_clocks),
            offline: Arc::clone(&self.place.offline),
        };
        dispatcher.install_checkpoint(checkpoint);
        if let Some(background) = self.shell.background() {
            background.set_passes(Arc::new(permission::JobPasses {
                permissions: Arc::clone(&self.permissions),
                read_only: self.place.read_only,
                dispatcher: Arc::downgrade(dispatcher),
            }));
        }
    }

    /// What settles whether a line of this session may run.
    fn gate(&self) -> Gate {
        Gate {
            permissions: Arc::clone(&self.permissions),
            desk: self.desk(),
            agent: self.place.agent.clone(),
            seat: self.place.seat.clone(),
            hooks: self.hooks.clone(),
            read_only: self.place.read_only,
            only: self.place.only_command.clone(),
            reviews: Reviews {
                session: self.settings.session_id.clone(),
                tree: self.place.tree.clone(),
                posture: self.shell.posture(),
                session_dir: self.settings.session_dir.clone(),
            },
        }
    }

    /// Where this session's own questions go.
    fn desk(&self) -> Desk {
        Desk {
            owner: Arc::clone(&self.approvals),
            emitter: self.emitter.clone(),
            redaction: self.redaction.clone(),
            ids: self.ids.clone(),
        }
    }

    /// Say that a person is attached to this session and can answer model
    /// questions. Without this, `ask-user` is neither visible nor able to wait.
    pub fn enable_owner_questions(&mut self) {
        self.owner_questions = true;
        self.permissions.take_questions();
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
        let redaction = self.redaction.clone();
        let prompt = prompt.to_owned();
        let meter = self.meter();
        self.title_task = Some(tokio::spawn(async move {
            // A title that cannot be had is not an event: the session is fine and
            // the first line of its first message is still its title.
            let Ok(title) = crate::titler::generate(&*providers, &redaction, &meter, &prompt).await
            else {
                return;
            };
            // The record that names the session is in the log before a name can
            // follow it, and a session that has ended takes no more.
            if identity.written() && emitter.failure().is_none() {
                emitter.commit(CommittedPayload::SessionRenamed {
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
        self.turn.steering.clone()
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
        self.hooks.set_confinement(&self.shell);
        self.hooks.set_redaction(&redaction);
        self.redaction = redaction;
        self.redact_job_logs();
        self.publish_aside();
    }

    /// Install the slash commands of the host, so that a message can name the skills among
    /// them. A reload replaces them.
    pub fn set_slash_commands(&mut self, commands: Vec<Arc<SlashCommandEntry>>) {
        self.names.skills.replace(commands);
    }

    /// Install what a message can name after an `@` besides files.
    pub fn set_name_sources(&mut self, sources: Vec<Arc<dyn NameSource>>) {
        self.names.sources.replace(sources);
    }

    /// Install what plugins give a conversation to begin with.
    pub fn set_opening_texts(&mut self, texts: Vec<Arc<dyn OpeningText>>) {
        self.openings.texts = texts;
    }

    /// Read the names in the first message this session is sent as `first` says, for a
    /// session that takes the place of the one the message was typed in. Every later
    /// message is read where this session works, and so is one that comes after a command
    /// the person ran, for which the session was moved then.
    pub fn set_first_names(&mut self, first: FirstNames) {
        self.names.set_first(first);
    }

    /// The name that is to be recorded with the first record.
    pub(crate) fn called(&self) -> Option<&str> {
        self.beside_identity
            .iter()
            .rev()
            .find_map(|record| match record {
                CommittedPayload::SessionRenamed { title, .. } => Some(title.as_str()),
                _ => None,
            })
    }

    /// Where names are looked up, shared with the handles that take messages.
    pub(crate) fn lookup(&self) -> names::Lookup {
        self.names.clone()
    }

    /// Background job logs are redacted as they are written, so the service
    /// holds the session's boundary too.
    fn redact_job_logs(&self) {
        if let Some(background) = self.shell.background() {
            background.set_redaction(self.redaction.clone());
            let emitter = self.emitter.clone();
            let redaction = self.redaction.clone();
            background.set_warning_sink(Arc::new(move |warning: Warning| {
                let message = redaction.redact_text(&warning.message);
                let hint = redaction.redact_text(&warning.hint);
                emitter.commit(CommittedPayload::Warning {
                    code: "sandbox.listen".to_owned(),
                    message,
                    hint: Some(hint),
                });
            }));
        }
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

    /// The transcript's entries, borrowed: what a caller that wants a length or a
    /// tail reads, since [`messages`](Self::messages) copies every one of them.
    #[must_use]
    pub fn entries(&self) -> &[Arc<TranscriptEntry>] {
        self.transcript.entries()
    }

    /// The transcript a provider would be sent next.
    #[must_use]
    pub fn messages(&self) -> Vec<Message> {
        self.transcript.messages()
    }

    /// Install the host-selected context policy.
    pub fn set_context_policy(&mut self, policy: Arc<dyn ContextPolicy>) {
        self.context_policy = policy;
        self.publish_aside();
    }

    /// The host's explicit reload entry point, when one was installed.
    pub(crate) fn refresher(&self) -> Option<Arc<dyn SessionRefresher>> {
        self.refresher.clone()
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
        let mut snapshot = self.emitter.history();
        snapshot.session = Some(self.info());
        snapshot.messages = self.transcript.messages();
        snapshot.ids = self
            .transcript
            .entries()
            .iter()
            .map(|entry| entry.id.clone())
            .collect();
        snapshot.last_message_id = self.transcript.last_message_id().cloned();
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
        let StagedReload {
            replaces,
            prompt_sha256,
            prompt_blob,
            chosen,
            retained,
            withdrawn,
            mut prepared,
        } = self.stage_reload(&mut refresh)?;
        let existing = self.settings.dispatcher.clone();

        let identity = self.identity.clone();
        let settling = identity.settling();
        if self.identity.written() {
            self.emitter.commit(CommittedPayload::SessionReloaded {
                system_prompt_sha256: prompt_sha256.clone(),
                system_prompt_blob: prompt_blob.clone(),
                system_prompt_layout: refresh.prompt.layout().filter(|_| replaces),
                plugins: refresh.plugins.clone(),
                api: Some(refresh.api.clone()),
                executor: Some(refresh.executor.clone()),
                reasoning_effort_cleared: withdrawn,
            });
            if let Some(error) = self.emitter.failure() {
                if let (Some(dispatcher), Some(prepared)) = (&existing, prepared.take()) {
                    dispatcher.abort_commands(prepared);
                }
                return Err(store_error(error));
            }
        }

        refresh.redaction.inherit_from(&self.redaction);
        let mut report = reload_report(&mut refresh, &prompt_sha256, &prompt_blob);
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
        let mut cache_causes = self.reload_cache_causes(&prompt_sha256, &refresh.reasoning);
        let tools = self.request_tools();
        if replaces {
            self.standing.replace(&refresh.prompt);
            self.prompt = refresh.prompt;
            self.prompt_sha256 = prompt_sha256;
        } else {
            self.standing.fresh = refresh.prompt;
        }
        self.provider = refresh.provider;
        // Adopt the surviving background service only once nothing fallible is
        // left: a failed reload must leave the old shell's service untouched.
        refresh.shell.adopt_background(self.shell.background());
        refresh.shell.lent_by(self.place.tree.attached_env());
        if let Some(room) = self.place.tree.room() {
            refresh.shell.set_room(room);
        }
        self.shell = refresh.shell;
        self.hooks.set_confinement(&self.shell);
        self.hooks.set_ending(false);
        let (removed, added) = self.hooks.replace(&refresh.hooks, &refresh.hook_timeouts);
        self.redaction = refresh.redaction;
        self.redact_job_logs();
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
        if let Some(permissions) = &refresh.permissions {
            self.permissions.configure(permissions);
        }
        if let Some(review) = refresh.review {
            self.permissions.review_with(review);
        }
        if withdrawn {
            self.remember_reasoning(&None);
        }
        self.settings.reasoning = refresh.reasoning;
        self.settings.reasoning_effort = retained;
        self.names.skills.replace(refresh.slash_commands);
        self.names.sources.replace(refresh.name_sources);
        self.openings.texts = refresh.opening_texts;
        self.names.protect(self.shell.posture().protected_paths);
        // The reload can have changed the model or the endpoint behind it.
        self.last_fingerprint = None;
        self.untried_effort = None;
        self.identity.seal(self.identity_records());
        self.sync_reasoning();
        if let Some(on_commit) = refresh.on_commit {
            on_commit();
        }
        // Commands are admitted again only now: one let in earlier would run
        // against the old redaction boundary or hand a child the old wiring.
        if let (Some(dispatcher), Some(prepared)) = (&existing, prepared) {
            dispatcher.apply_commands(prepared);
            dispatcher.keep_for_runs(&refresh.run_commands);
            dispatcher.keep_for_later(&refresh.later_commands);
        } else if let Some(dispatcher) = &fresh {
            self.open_dispatcher(dispatcher);
        }
        // After the commands, because the tool's text depends on them.
        if self.identity.written() && tools != self.request_tools() {
            cache_causes.push("the definition of the bash tool changed");
        }
        if !cache_causes.is_empty() {
            self.standing.renew_next();
        }
        self.publish_aside();
        self.publish_prompt();
        self.install_checkpoint();
        let cleared = chosen.filter(|_| withdrawn);
        self.warn_of_reload(&mut report, cleared, confinement, &cache_causes);
        drop(settling);
        // Last, with the new wiring all in place. A session that has not started
        // owes nobody an end, and announces whatever it holds when it does.
        if self.phase.live() {
            self.hand_over_hooks(&removed, &added, before).await;
        }
        Ok(report)
    }

    /// Ready a rebuilt set for this session, changing nothing on the session: what
    /// can refuse the reload before anything is recorded.
    fn stage_reload(&self, refresh: &mut SessionRefresh) -> Result<StagedReload> {
        // A key resolved for a model since switched away from is still in the
        // transcript, so the new boundary has to know it before it redacts
        // anything, the rebuilt prompt included. It keeps this session's
        // redactor when the reloaded set brought none. The session's own boundary stays as
        // it is until nothing can refuse the reload any more.
        refresh.redaction.learn_from(&self.redaction);
        refresh.shell.withhold(refresh.redaction.withheld());
        refresh.prompt = refresh.redaction.redact_prompt(&refresh.prompt);
        let prompt_sha256 = sha256_hex(refresh.prompt.text().as_bytes());
        let stored = match &self.settings.blobs {
            Some(store) => Some(store.write(refresh.prompt.text().as_bytes())?),
            None => None,
        };
        // The session goes on with the prompt it has where its model can be told what is
        // different. The new one is stored all the same, for when it takes that one's place.
        let replaces = self.prompt_sha256 != prompt_sha256
            && (!self.identity.written() || self.standing.replaceable(&refresh.prompt));
        let (prompt_sha256, prompt_blob) = if replaces {
            let blob = stored.unwrap_or_else(|| blob_ref(&prompt_sha256));
            (prompt_sha256, blob)
        } else {
            let held = self.prompt_sha256.clone();
            let blob = blob_ref(&held);
            (held, blob)
        };

        let chosen = self.settings.reasoning_effort.clone();
        let retained = chosen
            .clone()
            .filter(|effort| refresh.reasoning.supports(effort));
        if retained.is_none() {
            refresh
                .reasoning
                .check_default(&self.settings.provider, &self.settings.model)
                .map_err(|(problem, hint)| Error::Invalid(format!("{problem}; {hint}")))?;
        }
        if let Some(effort) = retained.as_ref().or(refresh.reasoning.default.as_ref()) {
            refresh
                .provider
                .accepts_reasoning_effort(effort)
                .map_err(|error| Error::Invalid(error.to_string()))?;
        }
        let withdrawn = chosen.is_some() && retained.is_none();

        let prepared = match &self.settings.dispatcher {
            Some(dispatcher) => Some(
                dispatcher
                    .prepare_commands(&refresh.commands)
                    .map_err(|error| Error::Other(error.to_string()))?,
            ),
            None => None,
        };
        Ok(StagedReload {
            replaces,
            prompt_sha256,
            prompt_blob,
            chosen,
            retained,
            withdrawn,
            prepared,
        })
    }

    /// Why this reload will reset the provider's prompt cache, if it will.
    fn reload_cache_causes(
        &self,
        prompt_sha256: &Sha256Hex,
        reasoning: &ReasoningProfile,
    ) -> Vec<&'static str> {
        let mut causes = Vec::new();
        if self.prompt_sha256 != *prompt_sha256 {
            causes.push(PROMPT_CHANGED);
        }
        if (self.settings.reasoning.caching == CacheMode::Markers)
            != (reasoning.caching == CacheMode::Markers)
        {
            causes.push(MARKERS_CHANGED);
        }
        causes
    }

    /// Start a dispatcher this session has just adopted accepting commands.
    fn open_dispatcher(&self, dispatcher: &Arc<Dispatcher>) {
        if self.owner_questions {
            dispatcher.install_questions(
                Arc::clone(&self.approvals),
                Arc::clone(&self.call_clocks),
                self.ids.clone(),
            );
        }
        dispatcher.activate();
    }

    /// Add to `report` what the person has to be told about the reload.
    fn warn_of_reload(
        &self,
        report: &mut ReloadReport,
        cleared: Option<ReasoningEffort>,
        confinement: Vec<Warning>,
        cache_causes: &[&str],
    ) {
        if let Some(dispatcher) = &self.settings.dispatcher {
            report.warnings.extend(dispatcher.warnings());
        }
        let mut pressing = Vec::new();
        if let Some(effort) = cleared {
            pressing.push(Warning::new(
                format!(
                    "the reasoning effort {effort} was cleared: the reloaded model does not \
                     declare it, so the model's configured default applies"
                ),
                "set reasoning_effort again for a value the reloaded model supports, or \
                 choose another model"
                    .to_owned(),
            ));
        }
        pressing.extend(confinement);
        report.warnings.extend(pressing.iter().cloned());
        report.attention.extend(pressing);
        if self.settings.reasoning.caching != CacheMode::None
            && let Some(note) = cache_reset_note(cache_causes)
        {
            report.warnings.push(Warning::new(note, CACHE_RESET_HINT));
        }
    }

    /// End the session for the hooks a reload removed, and start it for the ones
    /// it added.
    async fn hand_over_hooks(
        &mut self,
        removed: &HookChain,
        added: &HookChain,
        before: SessionInfo,
    ) {
        removed
            .run_session_end(SessionEndInput::new(before, EndReason::Completed), None)
            .await;
        self.observe_instructions("reload").await;
        let info = self.info();
        added
            .run_session_start(SessionStartInput::new(info), None)
            .await;
        let mut payload = self.hook_payload(HookPoint::SessionStart);
        payload.source = Some("reload".to_owned());
        let (_, said) = self.hooks.observe_for_model(payload, None).await;
        self.start_texts.extend(said);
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
        self.emitter.log_failure()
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

    /// Be told once the next turn's start has been recorded, or why it could
    /// not be.
    pub(crate) fn on_turn_started(&self, started: impl FnOnce(Result<()>) + Send + 'static) {
        *self
            .turn_started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(started));
    }

    /// Tell whoever asked to hear it how the next turn's start went.
    fn report_turn_start(&self, outcome: Result<()>) {
        let started = self
            .turn_started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(started) = started {
            started(outcome);
        }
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
        let attachments = self
            .prepare_attachments(attachments)
            .await
            // A driver answers its sender once the turn's start is recorded, and
            // a refused message records none.
            .inspect_err(|error| self.report_turn_start(Err(error.clone())))?;
        let origin = TurnOrigin::User {
            sent: None,
            queue_id: None,
            refused: None,
            names: Box::default(),
            from: None,
            typed: None,
            keyed: Vec::new(),
        };
        self.begin_turn(turn_id, input, attachments, origin, cancel)
            .await
    }

    /// [`send_as_with`](Self::send_as_with) for a message whose files were stored
    /// when it was accepted, for the model the session had then. A model it has since
    /// moved to that does not take them reads of each in words, as it does of any
    /// other file in the transcript.
    ///
    /// `refused` says that nobody could read the provider's key while the message waited
    /// for it, so the turn fails for that without asking again.
    pub(crate) async fn send_accepted(
        &mut self,
        turn_id: TurnId,
        message: Accepted,
        refused: Option<Error>,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        let origin = TurnOrigin::User {
            names: Box::new(message.names()),
            sent: message.sent,
            queue_id: message.queue_id,
            refused,
            from: message.input.from,
            typed: message.input.typed.map(Into::into),
            keyed: message.input.keyed,
        };
        self.begin_turn(turn_id, &message.input.text, message.files, origin, cancel)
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

    /// Read the session's mail as the turn `turn_id`: what its agents answered.
    ///
    /// Like a wake it runs no `UserMessage` hooks and does not name the session,
    /// because nobody typed it.
    pub(crate) async fn read_mail_as(
        &mut self,
        turn_id: TurnId,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        self.begin_turn(turn_id, "", Vec::new(), TurnOrigin::Mail, cancel)
            .await
    }

    /// Whether the newest turn failed, so that another one can go on with it.
    pub(crate) fn can_retry(&self) -> Result<()> {
        if self.emitter.newest_turn() == Some(TurnReason::Error) && !self.entries().is_empty() {
            return Ok(());
        }
        Err(Error::NotAvailable(
            "the newest turn did not fail, so there is nothing to try again".to_owned(),
        ))
    }

    /// Go on with the turn that failed as the turn `turn_id`, from what the log has.
    ///
    /// Nobody typed anything, so it runs no `UserMessage` hooks.
    pub(crate) async fn retry_as(
        &mut self,
        turn_id: TurnId,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        self.begin_turn(turn_id, "", Vec::new(), TurnOrigin::Retry, cancel)
            .await
    }

    async fn begin_turn(
        &mut self,
        turn_id: TurnId,
        input: &str,
        attachments: Vec<ContentPart>,
        mut origin: TurnOrigin,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        self.ensure_created();
        // A model wrote it, so nothing in it is the owner's word unless their surface says so.
        if self.settings.handed_off_from.is_some()
            && self.has_no_message()
            && let TurnOrigin::User {
                from: None, typed, ..
            } = &mut origin
        {
            typed.get_or_insert_default();
        }
        // Open from the first moment the turn is running, start hooks included,
        // so an input that arrives while they run is steered rather than queued.
        // The task that drives the session closes it when the turn is over.
        self.turn.steering.open(turn_id.clone());
        self.announce_start().await;
        // Whoever changes the files from outside is let finish first.
        let _files = match &self.settings.session_dir {
            Some(dir) => tokio::select! {
                lock = TurnLock::wait(dir) => lock,
                () = cancel.cancelled() => None,
            },
            None => None,
        };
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
        self.permissions.settle();
        self.budget().settle();
    }

    /// The cost limit that the person sets for the session.
    pub(crate) fn budget(&self) -> Budget {
        Budget {
            tree: self.place.tree.clone(),
            session: self.settings.session_id.clone(),
            identity: self.identity.clone(),
            emitter: self.emitter.clone(),
        }
    }

    /// How long the provider's cache is asked to keep the next request: as the config says,
    /// else for as long as the session's pauses make it worth. An agent is not kept waiting
    /// by anybody, so it stays with what the provider does by itself.
    fn cache_ttl(&self) -> Option<servo_agent_sdk::CacheTtl> {
        let profile = &self.settings.reasoning;
        profile.cache_ttl.or_else(|| {
            if !profile.adapts_cache_ttl || self.settings.depth > 0 {
                return None;
            }
            let last = *self.last_request.lock().expect("no holder of it panics");
            last.next(now_ms(), self.last_usage.map(|usage| usage.input_tokens))
        })
    }

    /// The key this session's requests name their prompt cache by.
    fn cache_key(&self) -> String {
        self.identity
            .cache_key()
            .unwrap_or_else(|| self.settings.session_id.to_string())
    }

    /// What does the same as [`ensure_created`](Self::ensure_created) for a message that
    /// is written down while something else holds the session.
    pub(crate) fn begins_log(&self) -> impl Fn() + Send + Sync + 'static {
        let identity = self.identity.clone();
        let permissions = Arc::clone(&self.permissions);
        let emitter = self.emitter.clone();
        let budget = self.budget();
        move || {
            identity.ensure_created(&emitter);
            permissions.settle();
            budget.settle();
        }
    }

    /// Have the log begin before what a plugin says or records in it.
    pub(crate) fn begin_plugins_log(&self) {
        self.hooks.begin_log_with(self.begins_log());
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
        identity.share_cache(own.cache_key());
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

    /// Build a configured-handler payload carrying the common fields.
    fn hook_payload(&self, point: HookPoint) -> HookPayload {
        let mut payload = HookPayload::new(point);
        payload.session_id = Some(self.settings.session_id.to_string());
        payload.cwd = Some(self.settings.cwd.clone());
        payload.depth = Some(self.settings.depth).filter(|depth| *depth > 0);
        payload
    }

    /// Tell the configured handlers what the prompt was built from.
    async fn observe_instructions(&self, trigger: &str) {
        for source in self.standing.fresh.sources() {
            let mut payload = self.hook_payload(HookPoint::InstructionsLoaded);
            payload.trigger = Some(trigger.to_owned());
            payload.path = Some(source.path.clone());
            payload.contribution = Some(source.contribution.clone());
            payload.kind = Some(source.kind.clone());
            payload.bytes = Some(source.bytes);
            payload.truncated = Some(source.truncated);
            self.hooks.observe(payload, None).await;
        }
    }

    /// Show the configured handlers the output a command's record will carry, with the
    /// `args` it ran with, and keep what they give the model.
    async fn observe_tool_output(
        &mut self,
        call_id: &CallId,
        args: &BashArgs,
        output: &BashOutput,
        cancel: &CancellationToken,
    ) {
        if !self.hooks.has(HookPoint::ToolAfter) {
            return;
        }
        let mut payload = self.hook_payload(HookPoint::ToolAfter);
        payload.call_id = Some(call_id.to_string());
        payload.tool_name = Some("bash".to_owned());
        payload.tool_input = serde_json::to_value(args).ok();
        payload.tool_output = Some(serde_json::json!({
            "text": output.text,
            "binary": output.binary,
            "output_bytes": output.output_bytes,
            "output_lines": output.output_lines,
        }));
        payload.exit_code = output.exit_code;
        payload.signal = output.signal;
        payload.timed_out = Some(output.timed_out);
        payload.job = output.job.clone();
        payload.truncated = Some(output.truncated);
        payload.output_path = output
            .output_path
            .as_ref()
            .map(|path| path.display().to_string());
        let (_, said) = self.hooks.observe_for_model(payload, Some(cancel)).await;
        self.turn.hook_texts.extend(said);
    }

    /// Run the user-message point, with configured handlers seeing the edits the
    /// plugin hooks made to the input, of which the owner typed `typed`. Input that came `from` somewhere else is said to be
    /// from outside, whatever its `source`. What the handlers give the model comes with the
    /// verdict, to be read after the message if that is recorded.
    async fn user_message_hooks(
        &self,
        input: &mut String,
        typed: &str,
        source: &str,
        from: Option<&str>,
        cancel: &CancellationToken,
    ) -> (Verdict, AfterMessage) {
        let from = from.map(str::to_owned);
        let read = UserMessageInput::new(std::mem::take(input))
            .with_from(from.clone())
            .with_typed(typed);
        let asked = self.hooks.run_user_message_for_model(read, Some(cancel));
        let (edited, verdict, mut said) = asked.await;
        *input = edited.input;
        if !matches!(verdict, Verdict::Continue) {
            return (verdict, AfterMessage::default());
        }
        let mut payload = self.hook_payload(HookPoint::UserMessage);
        payload.prompt = Some(input.clone());
        payload.source = Some(if from.is_some() { "outside" } else { source }.to_owned());
        payload.name = from;
        let (verdict, more) = self.hooks.observe_for_model(payload, Some(cancel)).await;
        said.texts.extend(more);
        (verdict, said)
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
        self.emitter.commit(CommittedPayload::Warning {
            code: "user_message_blocked".to_owned(),
            message,
            hint: Some(
                "adjust or disable the blocking user_message hook, or rephrase the prompt"
                    .to_owned(),
            ),
        });
    }

    /// Read what `names` hold into `text`, or say why the message cannot be
    /// sent: a skill it names cannot be loaded. `None` when the turn was cancelled
    /// meanwhile.
    ///
    /// Once the provider is prepared, because what is read is recorded, and redaction may
    /// know its key only then. Before the `user_message` hooks, because they decide about
    /// all the model is told.
    async fn read_names(
        &self,
        text: String,
        names: Names,
        cancel: &CancellationToken,
    ) -> Option<Result<names::Read, Warning>> {
        let Names {
            expand,
            excerpts,
            elsewhere,
        } = names;
        if expand.is_empty() && excerpts.is_empty() {
            return Some(Ok(names::Read::unnamed(text)));
        }
        let Elsewhere { folder, skills } = elsewhere.unwrap_or_else(|| self.names.here());
        let named = names::skills(&text, &expand);
        let loaded = match skills.load(&named, cancel).await? {
            Ok(loaded) => loaded,
            Err(unsent) => return Some(Err(unsent)),
        };
        let read = async {
            let (referred, notes) = tokio::join!(
                self.names.sources.read(&text, &expand),
                self.names
                    .sources
                    .notes(&text, &expand, self.hooks.session_handle())
            );
            let read = blocking(move || {
                Ok(names::read(
                    text, &loaded, &expand, &excerpts, referred, &folder,
                ))
            });
            read.await.map(|read| read.with_notes(notes))
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            read = read => read.ok().map(Ok),
        }
    }

    /// Tell the model what there is to know about the names in the message that was just
    /// recorded.
    fn note_names(&mut self, notes: Vec<NameNote>, manuals: Vec<String>, steered: bool) {
        for manual in manuals {
            self.tell_once(manual, steered);
        }
        for note in notes {
            self.record_quietly(note.text, steered);
            if let Some(manual) = note.manual {
                self.tell_once(manual, steered);
            }
        }
    }

    /// Tell the model `text` unless it still has it. One that was compacted or edited away it
    /// is told again.
    fn tell_once(&mut self, text: String, steered: bool) {
        let words = self.redaction.redact_text(&text);
        let told = |message: &Message| matches!(message, Message::Developer { content } if *content == words);
        if !self.reads(told) {
            self.record_quietly(text, steered);
        }
    }

    /// Whether the next request has a message that `is` the one looked for.
    fn reads(&self, is: impl Fn(&Message) -> bool) -> bool {
        let found = |entry: &&Arc<TranscriptEntry>| is(&entry.message);
        let mut found = self.transcript.entries().iter().filter(found).peekable();
        if found.peek().is_none() {
            return false;
        }
        let removed = self.removed();
        found.any(|entry| entry.id.as_ref().is_some_and(|id| !removed.contains(id)))
    }

    /// The messages that edits took out of the model's view. The log's history has every
    /// edit: a command commits its own there, past the session's transcript.
    fn removed(&self) -> BTreeSet<MsgId> {
        removed_ids(&self.emitter.history().edits)
    }

    /// Say what a message that was just recorded does not carry though it names it.
    fn warn_unread(&self, unread: Option<Warning>) {
        if let Some(unread) = unread {
            self.warn_of_names("mention_unread", unread);
        }
    }

    /// Say that a changed config was left alone, once nobody waits for the answer.
    pub(crate) fn config_not_applied(&self, error: &Error) {
        self.warn_of_names(
            "config_not_applied",
            Warning::new(
                format!(
                    "the changed config was not applied: {}",
                    crate::permissions::plain_error(error)
                ),
                "the session keeps its settings; fix the config, then run /reload",
            ),
        );
    }

    fn warn_of_names(&self, code: &str, mut warning: Warning) {
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut warning.message);
        }
        self.emitter.commit(CommittedPayload::Warning {
            code: code.to_owned(),
            message: warning.message,
            hint: Some(warning.hint),
        });
    }

    /// Take back a message that names a skill which cannot be loaded, and say so. The log
    /// has no message of it, as when a `user_message` hook refuses one.
    fn refuse_unloaded(&self, queue_id: Option<&QueueId>, why: Warning) {
        self.withdraw(queue_id, Withdrawal::Refused);
        self.warn_of_names("skill_not_loaded", why);
    }

    /// Ask the `session.start` hooks, once, before the first turn.
    ///
    /// The constructors are synchronous and a hook is not, so a session announces
    /// itself when it is first used rather than when it is opened. A session that is
    /// opened and never used never announces itself, and so has nothing to tear
    /// down: the pair stays honest at both ends.
    async fn announce_start(&mut self) {
        if !self.phase.announce() {
            return;
        }
        let report = self.approvals.report();
        if !report.asks {
            let mut payload = self.hook_payload(HookPoint::Headless);
            payload.approval_policy = Some(report.headless.as_str().to_owned());
            payload.depth = Some(self.settings.depth);
            self.hooks.observe(payload, None).await;
        }
        self.observe_instructions(self.announce_source).await;
        let info = self.info();
        self.hooks
            .run_session_start(SessionStartInput::new(info), None)
            .await;
        let mut payload = self.hook_payload(HookPoint::SessionStart);
        payload.source = Some(self.announce_source.to_owned());
        let (_, said) = self.hooks.observe_for_model(payload, None).await;
        self.start_texts.extend(said);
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
        self.end_with(reason, None).await
    }

    /// [`end`](Self::end), with the checked answer of the run that ends with the session
    /// as its last event.
    pub async fn end_with(
        &mut self,
        reason: EndReason,
        answer: Option<AnswerResult>,
    ) -> Result<()> {
        // Only an announced session is finished for good: one that is closed
        // before its first turn can still be used afterwards, and its single
        // `session.start`/`session.end` pair must not be spent on a close that
        // never began anything.
        // A driver stopped these already, while the log could still take the turns
        // they were in. This is for a session that is driven without one.
        self.agents().stop_all(StopAgents::ParentEnded).await;
        if !self.phase.announced() {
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
            let stopped = match self.shell.background() {
                Some(background) => background.stop_all().await,
                None => Ok(()),
            };
            save_session_usage(&self.emitter, self.settings.session_dir.as_deref());
            return stopped;
        }
        if !self.phase.end() {
            return Ok(());
        }
        if let Some(title) = self.title_task.take() {
            title.abort();
            let _ = title.await;
        }
        // A side question that is still out is recorded while the log takes it.
        self.emitter.outstanding().close();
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
            .run_session_end(SessionEndInput::new(info, reason), None)
            .await;
        let mut payload = self.hook_payload(HookPoint::SessionEnd);
        payload.reason = Some(reason.as_str().to_owned());
        self.hooks.observe(payload, None).await;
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
        // session could not be resumed in this process. The result goes in with it,
        // after every step above, since each of them can still write an event.
        //
        // Once that last record is in, save what the session used beside its log
        // while the sink still holds the lock, so a report can read that instead of
        // the whole log. A session whose log failed keeps no summary: a report must
        // read the failure for itself.
        let session_dir = self.settings.session_dir.clone();
        let emitter = &self.emitter;
        emitter.release_after_with(
            answer.map(|result| CommittedPayload::RunResult { result }),
            || save_session_usage(emitter, session_dir.as_deref()),
        );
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
            self.emitter.commit(CommittedPayload::Warning {
                code: "commands.left-running".to_owned(),
                message: format!(
                    "a command the turn left running could not be stopped: {}",
                    settled.failed.join("; ")
                ),
                hint: Some(
                    "inspect the process with /jobs, stop it, or restart the session".to_owned(),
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
        self.turn.open = Some(turn_id.clone());
        self.emitter.commit(CommittedPayload::TurnStarted {
            turn_id: turn_id.clone(),
        });
        self.report_turn_start(match self.emitter.failure() {
            Some(error) => Err(store_error(error)),
            None => Ok(()),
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
        self.turn.open = None;
        self.let_go_of_media();
        // First, so what the log has as steered after this record was not for this turn.
        self.turn.steering.shut();
        // What a surface asks of an idle session is read from here, so it has to
        // include the turn that just ended, and a surface asks once it is told of the end.
        self.sync_context();
        self.emitter.commit(CommittedPayload::TurnFinished {
            turn_id: turn_id.clone(),
            reason,
            stopped_by: stopped_by.clone(),
        });
        self.hooks
            .run_turn_end(TurnEndInput::new(turn_id.clone(), reason))
            .await;
        let mut payload = self.hook_payload(HookPoint::TurnEnd);
        payload.turn_id = Some(turn_id.to_string());
        payload.reason = Some(
            match reason {
                TurnReason::Completed => "completed",
                TurnReason::Interrupted => "interrupted",
                TurnReason::Error => "error",
                TurnReason::Stopped => "stopped",
                _ => "unknown",
            }
            .to_owned(),
        );
        payload.stopped_by =
            stopped_by.and_then(|stopped_by| serde_json::to_value(stopped_by).ok());
        self.hooks.observe(payload, None).await;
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
        let Some(turn_id) = self.turn.open.take() else {
            return;
        };
        // A reply whose record reached the sink and whose transcript entry did not:
        // the log announces its calls, so they are the ones that need results even
        // though nothing in memory holds them yet.
        let announcing = self.turn.announcing.take();
        // Still held means the transcript never took the reply.
        let unapplied = announcing.is_some();
        let calls = announcing.unwrap_or_else(|| self.transcript.last_reply_calls());
        // Both a call that never ran and one that was running when the provider
        // panicked produce nothing the log can vouch for, which is what the
        // synthesized result says.
        self.answer_unrun_calls(&calls, unapplied);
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

    /// Close a turn the model has answered.
    async fn finish_completed(&mut self, turn_id: &TurnId) -> Turn {
        self.turn_finished(turn_id, TurnReason::Completed, None)
            .await;
        Turn {
            reason: TurnReason::Completed,
            stopped_by: None,
        }
    }

    /// Close a turn a cancel ended, and report the ending its caller waits on.
    /// The `interrupt` handlers run before the terminal record.
    async fn finish_interrupted(&mut self, turn_id: &TurnId) -> Turn {
        let mut payload = self.hook_payload(HookPoint::Interrupt);
        payload.turn_id = Some(turn_id.to_string());
        payload.source = Some(self.interrupt_source().to_owned());
        self.hooks.observe(payload, None).await;
        self.turn_finished(turn_id, TurnReason::Interrupted, None)
            .await;
        Turn {
            reason: TurnReason::Interrupted,
            stopped_by: None,
        }
    }

    /// End a turn that was cut short before its message was recorded.
    ///
    /// An interrupt is a person's word on the message too. The end of the session is
    /// nobody's, so the log goes on saying that the message waits.
    async fn finish_unread(&mut self, turn_id: &TurnId, origin: &TurnOrigin) -> Turn {
        if self.interrupt_source() != "session_end" {
            self.withdraw(origin.queue_id(), Withdrawal::Interrupted);
        }
        self.turn_started(turn_id);
        self.finish_interrupted(turn_id).await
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

    /// Have the model read `text` with the first message, as words that are not its sender's
    /// but `from` somewhere else. What is said first is read first.
    pub fn read_beside_first(&mut self, from: impl Into<String>, text: impl Into<String>) {
        self.beside_first.push((from.into(), text.into()));
    }

    /// Have no message read `texts` that the one they came with did not, because it was
    /// never read itself.
    pub(crate) fn forget_beside(&mut self) {
        self.beside_first.clear();
        self.run_note = None;
    }

    /// Commit `text` as a message from the person and add it to the transcript, or as one
    /// `from` somewhere else, which the model is told is not theirs.
    ///
    /// The one place a person's words enter the log, so the message that opens a
    /// turn and one steered into it are redacted and recorded alike. `steered` says
    /// only which of the two it was: the model reads both the same way. What comes
    /// back is the text as it was recorded, after redaction.
    ///
    /// `typed` is what the person typed, which is recorded when it is not the text, and what
    /// of it came from the keyboard.
    ///
    /// `attachments` are the stored files that came with it. They go first, ahead
    /// of the text, which is how the model reads them and how an endpoint expects
    /// them; redaction is a text pass and never reads them.
    #[allow(clippy::too_many_arguments)]
    fn record_user_message(
        &mut self,
        mut text: String,
        attachments: Vec<ContentPart>,
        typed: Option<Typed>,
        steered: bool,
        sent: Option<Moment>,
        queue_id: Option<QueueId>,
        mut from: Option<String>,
    ) -> String {
        let typed = typed.map(|typed| {
            let logged = self.redaction.redact_text(&typed.text);
            let keyed = keyed::moved(&typed.text, &logged, &typed.keyed);
            (logged, (keyed, typed.drafted))
        });
        // An agent's messages belong to the work of the session the owner opened, which
        // hears of the ones that are the owner's where they are sent.
        if let Some(sent) = sent
            && self.depth() == 0
            && from.is_none()
        {
            self.place.tree.attention().owner_spoke(sent);
        }
        if from.is_none()
            && let Some(background) = self.shell.background()
        {
            background.heard_owner();
        }
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut text);
            if let Some(from) = &mut from {
                pass.name(from);
            }
        }
        let (typed, said) = typed.unzip();
        let (keyed, drafted) = said.unwrap_or_default();
        let typed = typed.filter(|typed| drafted || *typed != text);
        let msg_id = MsgId::from(self.mint("msg"));
        let payload = match from {
            Some(from) => {
                self.place.outside.store(true, Ordering::SeqCst);
                CommittedPayload::OutsideMessage {
                    msg_id,
                    content: outside::fenced(&from, attachments, text.clone()),
                    from,
                    steered,
                    queue_id,
                }
            }
            None => {
                let mut content = attachments;
                // A provider may refuse a part that says nothing, and files are a message.
                if !text.trim().is_empty() || content.is_empty() {
                    content.push(ContentPart::Text { text: text.clone() });
                }
                CommittedPayload::UserMessage {
                    msg_id,
                    content,
                    typed,
                    drafted,
                    keyed,
                    steered,
                    queue_id,
                }
            }
        };
        self.emitter.commit(payload.clone());
        self.transcript.apply(&EventPayload::from(payload));
        text
    }

    /// Record that the message `queue_id` names leaves the queue without being sent, if
    /// the log says that it waited.
    fn withdraw(&self, queue_id: Option<&QueueId>, why: Withdrawal) {
        if let Some(queue_id) = queue_id {
            self.emitter.commit(CommittedPayload::MessageWithdrawn {
                queue_id: queue_id.clone(),
                why,
            });
        }
    }

    /// Commit `text` as a developer message: words the harness put in the
    /// conversation, such as a settled job's wake-up. Redacted and recorded like
    /// any other message, but not steered and with no attachments of its own.
    ///
    /// `steered` says it reached a turn that was already running.
    fn record_developer_message(
        &mut self,
        text: String,
        trigger: Option<WakeTrigger>,
        steered: bool,
    ) -> String {
        self.record_developer(text, trigger, steered, false)
    }

    /// Record what only the model needs to be told.
    fn record_quietly(&mut self, text: String, steered: bool) {
        self.record_developer(text, None, steered, true);
    }

    /// Tell the model what the system prompt no longer says rightly.
    fn record_prompt_changes(
        &mut self,
        text: String,
        parts: Vec<PromptPart>,
        steered: bool,
    ) -> MsgId {
        let msg_id = MsgId::from(self.mint("msg"));
        self.commit_developer(CommittedPayload::DeveloperMessage {
            msg_id: msg_id.clone(),
            content: self.redaction.redact_text(&text),
            trigger: None,
            steered,
            quiet: true,
            prompt_changes: parts,
        });
        msg_id
    }

    fn commit_developer(&mut self, payload: CommittedPayload) {
        self.emitter.commit(payload.clone());
        self.transcript.apply(&EventPayload::from(payload));
    }

    fn record_developer(
        &mut self,
        mut text: String,
        trigger: Option<WakeTrigger>,
        steered: bool,
        quiet: bool,
    ) -> String {
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut text);
        }
        let msg_id = MsgId::from(self.mint("msg"));
        self.commit_developer(CommittedPayload::DeveloperMessage {
            msg_id,
            content: text.clone(),
            trigger,
            steered,
            quiet,
            prompt_changes: Vec::new(),
        });
        text
    }

    /// [`keep_attachments`] for a message this session is about to record,
    /// holding the bytes for the requests that will cite them.
    async fn prepare_attachments(&self, attachments: Vec<Attachment>) -> Result<Vec<ContentPart>> {
        let stored =
            keep_attachments(&self.settings, self.settings.blobs.clone(), attachments).await?;
        let mut held = self
            .media
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(stored
            .into_iter()
            .map(|(part, blob, bytes)| {
                held.insert(blob, bytes);
                part
            })
            .collect())
    }

    /// Why the model is shown no pictures, when it is declared not to take them.
    fn refuses_pictures(&self) -> Option<String> {
        let settings = &self.settings;
        (!settings.reasoning.accepts(Part::Image)).then(|| {
            settings
                .reasoning
                .part_refusal(&settings.provider, &settings.model, Part::Image)
        })
    }

    /// Store what a call's commands handed over, and say which parts its result holds. One
    /// that cannot be stored is left out, and the user is told: the command itself is done.
    async fn keep_pictures(&self, pictures: Vec<Attachment>) -> Vec<ContentPart> {
        match self.prepare_attachments(pictures).await {
            Ok(parts) => parts,
            Err(error) => {
                self.emitter.commit(CommittedPayload::Warning {
                    code: ATTACHMENTS_WARNING.to_owned(),
                    message: self.scrubbed(format!("a command's picture was left out: {error}")),
                    hint: Some("free some disk space, then ask for the picture again".to_owned()),
                });
                Vec::new()
            }
        }
    }

    /// Hold no attachment longer than the turn whose requests cite it, where it can be read
    /// again for the next one.
    fn let_go_of_media(&self) {
        if self.settings.blobs.is_some() {
            *self
                .media
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Media::default();
        }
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
            let (Message::User { content, .. }
            | Message::Outside { content, .. }
            | Message::Tool { content, .. }) = message
            else {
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
    /// Read from the store the first time a turn cites one, and checked
    /// against its own name then: a blob that no longer hashes to its reference
    /// must not be sent as though it did.
    async fn load_media(&self, messages: &[Message]) -> Result<Media> {
        let missing: BTreeSet<BlobRef> = {
            let held = self
                .media
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            messages
                .iter()
                .filter_map(|message| match message {
                    Message::User { content, .. }
                    | Message::Outside { content, .. }
                    | Message::Tool { content, .. } => Some(content),
                    _ => None,
                })
                .flatten()
                .filter_map(attachment_of)
                .map(|(_, blob)| blob)
                .filter(|blob| held.get(blob).is_none())
                .cloned()
                .collect()
        };
        let read = match missing.first() {
            None => Vec::new(),
            Some(first) => {
                let store = self.settings.blobs.clone().ok_or_else(|| {
                    Error::Other(format!(
                        "attachment {first} cannot be read back: this session has no blob store"
                    ))
                })?;
                blocking(move || {
                    missing
                        .into_iter()
                        .map(|blob| {
                            let bytes = stored_attachment(&*store, &blob)?;
                            Ok((blob, bytes))
                        })
                        .collect::<Result<Vec<_>>>()
                })
                .await?
            }
        };
        let mut held = self
            .media
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (blob, bytes) in read {
            held.insert(blob, bytes);
        }
        Ok(held.clone())
    }

    /// Take the input steered into this turn since the last round, one message
    /// each and in the order it arrived, and say whether there was any.
    ///
    /// Breaks with the verdict of a `user_message` hook that refused one, which ends
    /// the turn the way it ends one at its start: nothing is committed for the
    /// refused input, and what was left behind it stays in the inbox for the task
    /// that drives the session to queue. Input left alone because the turn was
    /// cancelled is requeued the same way.
    async fn deliver_steering(
        &mut self,
        turn_id: &TurnId,
        cancel: &CancellationToken,
    ) -> ControlFlow<Verdict, bool> {
        let mut delivered = false;
        while !cancel.is_cancelled()
            && let Some(next) = self.turn.steering.next()
        {
            let Next {
                text,
                typed,
                names,
                from,
                queue_id,
            } = next;
            // An interrupt while it is read leaves it as it was typed, for the turn that
            // the task driving the session makes of it.
            let Some(read) = self.read_names(text, names, cancel).await else {
                break;
            };
            let names::Read {
                mut text,
                warning,
                notes,
                manuals,
            } = match read {
                Ok(read) => read,
                Err(unsent) => {
                    if let Some(message) = self.turn.steering.read(queue_id.as_ref()) {
                        self.refuse_unloaded(message.queue_id.as_ref(), unsent);
                        self.emitter.commit(CommittedPayload::SteerRefused {
                            turn_id: turn_id.clone(),
                        });
                    }
                    continue;
                }
            };
            let mut refused = None;
            let mut said = AfterMessage::default();
            if self.hooks.has(HookPoint::UserMessage) {
                let verdict;
                (verdict, said) = self
                    .user_message_hooks(&mut text, &typed, "steered", from.as_deref(), cancel)
                    .await;
                // A cancel that landed while the hooks ran leaves the chain
                // answering `Continue` for hooks that never finished, so the input
                // cannot be committed as though they had: it stays as typed, for
                // the task that drives the session to run as a turn of its own,
                // hooks and all.
                if cancel.is_cancelled() {
                    break;
                }
                if verdict.is_stop() || matches!(verdict, Verdict::Block { .. }) {
                    refused = Some(verdict);
                }
            }
            // It waited while the hooks read it, so a person may have it back, and
            // then what they made of it no longer matters.
            let Some(message) = self.turn.steering.read(queue_id.as_ref()) else {
                continue;
            };
            if let Some(verdict) = refused {
                self.withdraw(message.queue_id.as_ref(), Withdrawal::Refused);
                self.emitter.commit(CommittedPayload::SteerRefused {
                    turn_id: turn_id.clone(),
                });
                self.warn_blocked_user_message(&verdict);
                return ControlFlow::Break(verdict);
            }
            let Accepted {
                input,
                files,
                sent,
                queue_id,
                ..
            } = message;
            self.record_user_message(
                text,
                files,
                Some(Typed {
                    text: input.typed.unwrap_or(input.text),
                    keyed: input.keyed,
                    drafted: false,
                }),
                true,
                sent,
                queue_id,
                input.from,
            );
            for OutsideText { from, text, .. } in input.beside {
                self.record_user_message(text, Vec::new(), None, true, None, None, Some(from));
            }
            self.note_names(notes, manuals, true);
            self.tell_of_hosted_work(true);
            self.tell_after(said, true);
            self.warn_unread(warning);
            delivered = true;
        }
        ControlFlow::Continue(delivered)
    }

    /// Commit everything in the session's mail, as one message from the harness and,
    /// when agents answered, one with what they said.
    ///
    /// Two because they do not carry the same authority: the first holds only what
    /// Servo knows, and the second goes out as words nobody vouches for. The notice
    /// is written first, so an answer in the log is always one that was announced.
    /// `steered` says a turn was already running.
    async fn deliver_mail(&mut self, steered: bool) {
        let Some(mut delivery) = self.agents().mail().take() else {
            return;
        };
        self.deliver_directions(std::mem::take(&mut delivery.directed), steered);
        if delivery.notes.is_empty() && delivery.reports.is_empty() {
            return;
        }
        for report in &mut delivery.reports {
            if let Some(pass) = self.redaction.pass() {
                pass.text(&mut report.words);
            }
            let word = report.agent.word();
            report.words = self.shell.shortened(word, &report.words).await;
        }
        // Made now, so nothing an agent wrote can have it.
        let token = crate::id::new_id_string().split_off(14).to_lowercase();
        self.record_developer_message(delivery.notice(&token), delivery.trigger(), steered);
        let Some(mut content) = delivery.answers(&token) else {
            return;
        };
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut content);
        }
        let payload = CommittedPayload::AgentReport {
            msg_id: MsgId::from(self.mint("msg")),
            content,
            agents: delivery.speakers(),
        };
        self.emitter.commit(payload.clone());
        self.transcript.apply(&EventPayload::from(payload));
    }

    /// Commit a notice of what the owner told agents, and their words after it.
    ///
    /// The notice first, so words that are the owner's are always announced as not meant
    /// for this session.
    fn deliver_directions(&mut self, directed: Vec<Directed>, steered: bool) {
        let Some(notice) = crate::agents::directions(&directed) else {
            return;
        };
        self.record_quietly(notice, steered);
        let (directed, content) = directed
            .into_iter()
            .map(|directed| {
                let text = self.redaction.redact_text(&directed.words);
                (directed.seq, ContentPart::Text { text })
            })
            .unzip();
        let payload = CommittedPayload::AgentDirections {
            msg_id: MsgId::from(self.mint("msg")),
            content,
            directed,
        };
        self.emitter.commit(payload.clone());
        self.transcript.apply(&EventPayload::from(payload));
    }

    async fn run_turn(
        &mut self,
        turn_id: TurnId,
        input: &str,
        attachments: Vec<ContentPart>,
        mut origin: TurnOrigin,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        let outside = match &origin {
            // What a plugin starts a turn with can hold a stranger's comment.
            TurnOrigin::Developer {
                trigger: Some(WakeTrigger::Plugin { .. }),
            } => true,
            // It has what the turn before it had, which is not known of one that ran
            // before the session was opened again.
            TurnOrigin::Retry => !self.turn.any_began || self.place.outside.load(Ordering::SeqCst),
            _ => false,
        };
        self.turn.begin();
        self.place.outside.store(outside, Ordering::SeqCst);
        // A turn cancelled before it starts asks nothing of the provider, so nobody knows
        // the key that a person's message may have in it. What the harness says is recorded
        // all the same, because nobody would say it again.
        let preparation = if cancel.is_cancelled() {
            if matches!(origin, TurnOrigin::User { .. }) {
                return Ok(self.finish_unread(&turn_id, &origin).await);
            }
            None
        } else if let Some(refused) = origin.refused() {
            Some(Err(refused))
        } else {
            // Resolve anything the provider needs, such as a keychain-backed key,
            // before the input or redaction snapshots are written. The wait runs as
            // an awaited task off the actor so an interrupt still reaches it.
            let Some(result) = prepare_unless_cancelled(self.provider.as_ref(), cancel).await
            else {
                return Ok(self.finish_unread(&turn_id, &origin).await);
            };
            Some(result)
        };

        let mut text = input.to_owned();
        let mut unread = None;
        let (mut notes, mut manuals) = (Vec::new(), Vec::new());
        // Not for a turn that was cancelled before it started: nobody waits for it, so
        // its message is recorded as it was typed.
        if preparation.is_some()
            && let TurnOrigin::User { names, .. } = &mut origin
        {
            let names = std::mem::take(&mut **names);
            let Some(read) = self.read_names(text, names, cancel).await else {
                return Ok(self.finish_unread(&turn_id, &origin).await);
            };
            let read = match read {
                Ok(read) => read,
                Err(unsent) => {
                    self.refuse_unloaded(origin.queue_id(), unsent);
                    self.turn_started(&turn_id);
                    self.turn_finished(&turn_id, TurnReason::Stopped, None)
                        .await;
                    return Ok(Turn {
                        reason: TurnReason::Stopped,
                        stopped_by: None,
                    });
                }
            };
            (text, unread) = (read.text, read.warning);
            (notes, manuals) = (read.notes, read.manuals);
        }
        let said = match self
            .gate_turn(&turn_id, &mut text, input, &origin, cancel)
            .await
        {
            ControlFlow::Break(turn) => return Ok(turn),
            ControlFlow::Continue(said) => said,
        };
        let from_owner = matches!(origin, TurnOrigin::User { .. });
        let at_start = std::mem::take(&mut self.start_texts);
        self.tell_of_hooks(at_start);
        self.open_with_texts(cancel).await;
        // A turn that is tried again ends with the words that were cut off, and what it
        // says of them has to come right after.
        if !matches!(origin, TurnOrigin::Retry) {
            self.settle_prompt(false);
        }
        if matches!(origin, TurnOrigin::Mail) {
            self.deliver_mail(false).await;
        } else {
            // Before the message, so the last words the model reads are the ones for it.
            let directed = self.agents().mail().take_directed();
            self.deliver_directions(directed, false);
            self.record_input(text, input, attachments, origin);
        }
        self.note_names(notes, manuals, false);
        if from_owner {
            self.tell_of_hosted_work(false);
        }
        self.tell_after(said, false);
        self.warn_unread(unread);

        self.turn_started(&turn_id);
        let Some(preparation) = preparation else {
            return Ok(self.finish_interrupted(&turn_id).await);
        };
        let mut preparation = Some(preparation);
        // True until the turn's first request is built, which is the one that may
        // force a tool call.
        let mut opening = true;
        // Whether the last reply asked for no work, so that the turn goes on only for
        // input that was steered into it, or for an agent's answer.
        let mut answered = false;

        loop {
            // Before the model is asked again, not after: a log with a hole in it
            // must not be extended with a request built on top of the hole.
            if let Some(error) = self.emitter.failure() {
                return Err(store_error(error));
            }

            // Here rather than inside the round, so a round that starts has its slot
            // and what arrived while it waited for one is read below. A cancel ends
            // the wait, and the round after it.
            if let Some(seat) = self.place.seat.clone() {
                tokio::select! {
                    biased;
                    () = seat.take(Turnstile::Returning) => {}
                    () = cancel.cancelled() => {}
                }
            }

            // The boundary between rounds: the first request has the opening
            // message to read, and every later one has the results of the calls
            // before it. Steered input lands here and nowhere in between, so a
            // reply's calls are never split by words the model has not seen.
            match self.deliver_steering(&turn_id, cancel).await {
                ControlFlow::Break(verdict) => {
                    return Ok(self.finish_stopped(&turn_id, &verdict).await);
                }
                // That input was taken back, so there is nothing to ask the model, unless
                // an agent's answer is what the turn goes on for.
                ControlFlow::Continue(false)
                    if answered && !cancel.is_cancelled() && !self.agents().mail().waiting() =>
                {
                    if let Some(turn) = self.end_answered(&turn_id, cancel).await {
                        return Ok(turn);
                    }
                    // Kept going by a hook, whose reason is read next.
                    answered = self.turn.ending != Ending::Working;
                    continue;
                }
                ControlFlow::Continue(_) => {}
            }
            self.deliver_mail(true).await;

            // With `--on-ask fail`, an agent can be what met the question nobody
            // answers, and between two calls only this says so.
            if let Some(refusal) = self.permissions.unanswered() {
                return Ok(self.finish_stopped(&turn_id, &stopped_for(refusal)).await);
            }

            // A provider that could not be prepared fails the first round, with no
            // request sent: the input is in the log, and the turn says why.
            if let Some(Err(error)) = preparation.take() {
                return Err(self.fail_unprepared(&turn_id, error).await);
            }

            // Again before each request: a compaction may have taken out what the model
            // had been told. What came to be there since is told here, after the message
            // that the owner sent.
            self.take_in_commands();
            self.settle_prompt(true);
            self.prompt_sent();
            let first = std::mem::take(&mut opening);
            let reply = match self.ask_model(&turn_id, cancel, first).await {
                Round::Reply(reply) => {
                    self.untried_effort = None;
                    reply
                }
                Round::Interrupted(reply) => {
                    return self.interrupt_round(&turn_id, reply, cancel).await;
                }
                Round::Failed { error, said, .. } => {
                    return self.fail_round(&turn_id, error, said, cancel).await;
                }
                Round::Stopped(verdict) => {
                    // The input is already in the log, so the turn ends with a
                    // reason rather than vanishing: a plugin that caps requests says
                    // so on the turn whose request it refused.
                    return Ok(self.finish_stopped(&turn_id, &verdict).await);
                }
            };

            if let Some(turn) = self.take_reply(&turn_id, reply, cancel).await? {
                return Ok(turn);
            }
            answered = self.turn.ending != Ending::Working;
        }
    }

    /// Let the hooks end a turn before its input is committed. `text` is the input
    /// as a `user_message` hook left it. Breaks with the ended turn, or goes on with what
    /// the hooks give the model.
    async fn gate_turn(
        &mut self,
        turn_id: &TurnId,
        text: &mut String,
        input: &str,
        origin: &TurnOrigin,
        cancel: &CancellationToken,
    ) -> ControlFlow<Turn, AfterMessage> {
        let mut said = AfterMessage::default();
        if matches!(origin, TurnOrigin::User { .. }) && self.hooks.has(HookPoint::UserMessage) {
            let typed = match origin {
                TurnOrigin::User { typed, .. } => typed.as_deref().unwrap_or(input),
                _ => input,
            };
            let verdict;
            (verdict, said) = self
                .user_message_hooks(text, typed, "user", origin.from(), cancel)
                .await;
            if cancel.is_cancelled() {
                return ControlFlow::Break(self.finish_unread(turn_id, origin).await);
            }
            if verdict.is_stop() || matches!(verdict, Verdict::Block { .. }) {
                self.withdraw(origin.queue_id(), Withdrawal::Refused);
                self.warn_blocked_user_message(&verdict);
                return ControlFlow::Break(self.stop_turn(turn_id, &verdict).await);
            }
        }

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
                return ControlFlow::Break(self.finish_unread(turn_id, origin).await);
            }
            if verdict.is_stop() {
                self.withdraw(origin.queue_id(), Withdrawal::Refused);
                return ControlFlow::Break(self.stop_turn(turn_id, &verdict).await);
            }
        }
        ControlFlow::Continue(said)
    }

    /// Whether nobody has written to the session yet, a developer message aside.
    fn has_no_message(&self) -> bool {
        !self.transcript.entries().iter().any(|entry| {
            let written = matches!(
                entry.message,
                Message::User { .. } | Message::Outside { .. }
            );
            let id = entry.id.as_ref();
            written && !id.is_some_and(|id| self.transcript.is_directions(id))
        })
    }

    /// Commit the message that opens a turn.
    fn record_input(
        &mut self,
        text: String,
        input: &str,
        attachments: Vec<ContentPart>,
        origin: TurnOrigin,
    ) {
        match origin {
            TurnOrigin::User {
                sent,
                queue_id,
                from,
                typed,
                keyed,
                ..
            } => {
                // A session with no message from a person yet starts its title
                // here, even if a developer turn ran first: a resume or a fork
                // brings a person's history with it and keeps the title it has. One that
                // began with text from somewhere else is called by where that came from,
                // which a title a model made of it would not say.
                let first = from.is_none() && self.has_no_message();
                let text = self.record_user_message(
                    text,
                    attachments,
                    Some(Typed {
                        text: typed.map_or_else(|| input.to_owned(), Into::into),
                        keyed,
                        drafted: first && self.settings.handed_off_from.is_some(),
                    }),
                    false,
                    sent,
                    queue_id,
                    from,
                );
                for (from, text) in std::mem::take(&mut self.beside_first) {
                    self.record_user_message(text, Vec::new(), None, true, None, None, Some(from));
                }
                if let Some(note) = self.run_note.take() {
                    self.tell_once(note, false);
                }
                if first {
                    self.title_from(&text);
                } else {
                    self.auto_title = false;
                }
            }
            TurnOrigin::Developer { trigger } => {
                self.record_developer_message(text, trigger, false);
            }
            // Read from the mail instead, by the caller.
            TurnOrigin::Mail => {}
            // Some models refuse a request that ends with their own words.
            TurnOrigin::Retry => {
                let broken = self.transcript.entries().last();
                if broken.is_some_and(|it| matches!(it.message, Message::Assistant { .. })) {
                    self.record_quietly(BROKEN_OFF.to_owned(), false);
                }
            }
        }
    }

    /// End a turn whose provider could not be prepared, answering why.
    async fn fail_unprepared(&mut self, turn_id: &TurnId, error: Error) -> Error {
        let redacted = self.redaction.redact_error(error);
        self.emitter.commit(CommittedPayload::ModelError {
            req_id: ReqId::from("req_unknown"),
            error_kind: error_kind(&redacted),
            status: redacted.status(),
            message: redacted.to_string(),
        });
        self.turn_finished(turn_id, TurnReason::Error, None).await;
        redacted
    }

    /// End a turn whose round was cancelled.
    async fn interrupt_round(
        &mut self,
        turn_id: &TurnId,
        reply: Reply,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
        // A cancelled round that produced nothing is not a reply: the
        // log records that the model was asked and nothing came back,
        // not an empty message the transcript would have to carry.
        let calls = if !reply.text().is_empty() || !reply.calls().is_empty() {
            self.record(reply, true, cancel).await?
        } else {
            Vec::new()
        };
        // A call that arrived in full but never ran still needs a
        // result, or the next request would be an invalid conversation.
        self.answer_unrun_calls(&calls, false);
        Ok(self.finish_interrupted(turn_id).await)
    }

    /// End a turn whose round failed, answering the failure.
    async fn fail_round(
        &mut self,
        turn_id: &TurnId,
        error: Error,
        said: Reply,
        cancel: &CancellationToken,
    ) -> Result<Turn> {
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
            self.record(text_only, true, cancel).await?;
        }
        // Only an answer from the endpoint replaces what the last one
        // said: a failure before the request left, or on the wire, is
        // not the endpoint saying the request fits. Only the structured
        // code counts; the message's words are never read for it.
        if error.is_context_length() {
            self.set_rejected_for_length(true);
        } else if error.status().is_some() {
            self.set_rejected_for_length(false);
        }
        if crate::provider::rejects_effort(&error) {
            self.give_up_rejected_effort()?;
        }
        self.turn_finished(turn_id, TurnReason::Error, None).await;
        Err(error)
    }

    /// Record a complete reply and run its calls. Answers the turn's ending, or
    /// `None` when the model is to be asked again.
    async fn take_reply(
        &mut self,
        turn_id: &TurnId,
        reply: Reply,
        cancel: &CancellationToken,
    ) -> Result<Option<Turn>> {
        let finish = finish_of(&reply);
        let served = reply.served.clone();
        // Decided before the reply is committed, because committing it is what
        // makes it the turn's last: from the moment the inbox is shut an input
        // queues instead, and until then one already accepted is read before
        // the turn may end. A reply with calls is never the last.
        // An agent's answer that is waiting keeps the turn going the same way.
        // Where a hook can keep the turn going, it is asked about the committed reply, and
        // whether that is the last one is decided after it answered.
        self.turn.ending = match reply.calls().is_empty() {
            false => Ending::Working,
            true if ended_well(&finish) => Ending::Answered,
            true => Ending::Broken,
        };
        let last = self.turn.ending != Ending::Working
            && !self.asks_before_end()
            && !self.agents().mail().waiting()
            && self.turn.steering.close_if_empty();
        let calls = self.record(reply, false, cancel).await?;

        // A cancel that arrived while the reply was being recorded — a
        // `model.response` hook is where one does — ends the turn here. A reply
        // with no calls has no call for the check below to stop in front of,
        // and finishing it as completed would lose the interrupt.
        if cancel.is_cancelled() {
            self.answer_unrun_calls(&calls, false);
            return Ok(Some(self.finish_interrupted(turn_id).await));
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
            self.note_answer(&finish);
            if last {
                return Ok(Some(self.finish_completed(turn_id).await));
            }
            // Input that was steered in while the model answered keeps the turn going. The
            // answer is committed, so the words are answered inside the turn they were
            // steered into.
            return Ok(self.end_answered(turn_id, cancel).await);
        }

        for call in &calls {
            if cancel.is_cancelled() || self.emitter.failure().is_some() {
                break;
            }
            if let Some(verdict) = self.run_call(call, cancel).await {
                self.answer_unrun_calls(&calls, false);
                self.tell_of_tools();
                return Ok(Some(self.finish_stopped(turn_id, &verdict).await));
            }
        }
        if cancel.is_cancelled() {
            self.answer_unrun_calls(&calls, false);
            self.tell_of_tools();
            return Ok(Some(self.finish_interrupted(turn_id).await));
        }
        self.tell_of_tools();
        Ok(None)
    }

    /// Whether a `pre_turn_end` handler is asked before the turn ends with its last reply.
    fn asks_before_end(&self) -> bool {
        self.turn.ending == Ending::Answered
            && self.settings.depth == 0
            && self.hooks.has(HookPoint::PreTurnEnd)
    }

    /// Whether the turn has something to read before it can end.
    fn has_unread(&self) -> bool {
        self.agents().mail().waiting() || self.turn.steering.has_input()
    }

    /// End the turn after an answer, unless something waits to be read or a `pre_turn_end`
    /// handler keeps it going. `None` when the turn goes on, and [`Ending::Working`] then
    /// says that it does because of a handler.
    async fn end_answered(&mut self, turn_id: &TurnId, cancel: &CancellationToken) -> Option<Turn> {
        if self.has_unread() {
            return None;
        }
        if self.asks_before_end() {
            let mut payload = self.hook_payload(HookPoint::PreTurnEnd);
            payload.turn_id = Some(turn_id.to_string());
            payload.answer = self.last_reply().map(|reply| reply.text);
            payload.continued = Some(self.turn.continued);
            let (_, mut kept) = self.hooks.observe_for_model(payload, Some(cancel)).await;
            if cancel.is_cancelled() {
                return Some(self.finish_interrupted(turn_id).await);
            }
            // The owner goes first, and the handlers are asked again after the next answer.
            if self.has_unread() {
                return None;
            }
            // The one that blocked, since that ends the point.
            if let Some(kept) = kept.pop() {
                if self.turn.continued < MAX_CONTINUED {
                    self.turn.continued += 1;
                    self.turn.ending = Ending::Working;
                    self.record_hook_text(&kept);
                    return None;
                }
                self.warn_continued(&kept);
            }
        }
        // Input can arrive until the inbox is shut.
        if !self.turn.steering.close_if_empty() {
            return None;
        }
        Some(self.finish_completed(turn_id).await)
    }

    /// Say that a hook was not heard, because it had kept the turn going often enough.
    fn warn_continued(&self, kept: &HookText) {
        self.emitter.commit(CommittedPayload::Warning {
            code: "hook_continue_limit".to_owned(),
            message: format!(
                "hooks kept this turn going {MAX_CONTINUED} times, so it ended although hook {} \
                 is not satisfied: {}",
                kept.name,
                crate::host::one_line(&kept.text, REASON_CHARS)
            ),
            hint: Some(
                "send a message to go on, or check what the pre_turn_end hook asks for".to_owned(),
            ),
        });
    }

    /// Have the model read what the `tool_after` handlers of its last reply's calls gave it.
    fn tell_of_tools(&mut self) {
        let said = std::mem::take(&mut self.turn.hook_texts);
        self.tell_of_hooks(said);
    }

    /// Have the model read what the `user_message` hooks gave it with the message that was
    /// just recorded.
    fn tell_after(&mut self, said: AfterMessage, steered: bool) {
        for note in said.notes {
            self.record_quietly(note, steered);
        }
        for reminder in said.reminders {
            self.tell_once(reminder, steered);
        }
        self.tell_of_hooks(said.texts);
        // A log that failed did not keep them, so whoever opens the session next is told.
        if self.emitter.failure().is_some() {
            return;
        }
        for patch in said.patches {
            // One that panics said its part, and is no reason to lose the turn.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| patch.was_told()));
        }
    }

    /// Record what hooks gave the model, leaving out a text that the conversation still has
    /// from the same hook.
    fn tell_of_hooks(&mut self, said: Vec<HookText>) {
        for said in said {
            if !self.holds(&said) {
                self.record_hook_text(&said);
            }
        }
    }

    /// Say beside a message of the owner how the work that plugins host for the session
    /// stands.
    fn tell_of_hosted_work(&mut self, steered: bool) {
        for said in self.agents().beside_message() {
            self.record_quietly(said, steered);
        }
    }

    /// Whether the model still reads this text of this hook.
    fn holds(&self, said: &HookText) -> bool {
        let words = Some((said.name.as_str(), said.text.as_str()));
        self.reads(|message| match message {
            Message::Report { content } => hook_words(content) == words,
            _ => false,
        })
    }

    /// Commit a hook's text and add it to the transcript.
    fn record_hook_text(&mut self, said: &HookText) {
        let payload = CommittedPayload::HookContext {
            msg_id: MsgId::from(self.mint("msg")),
            event: said.event,
            handler: said.handler.clone(),
            name: said.name.clone(),
            content: said.framed(),
            quiet: said.quiet,
        };
        self.emitter.commit(payload.clone());
        self.transcript.apply(&EventPayload::from(payload));
    }

    /// Keep how a reply with no calls ended. Set from every one, not only a cut
    /// one: a reply that hit the limit can be followed by another in the same turn
    /// when steered input arrived, and the answer is the last one.
    fn note_answer(&mut self, finish: &FinishReason) {
        self.turn.last_reply_truncated = finish.is_length();
        self.turn.last_reply_refused =
            finish.is_refusal() || finish.as_str() == CONTENT_FILTER_FINISH;
        if finish.is_length() {
            self.emitter.commit(CommittedPayload::Warning {
                code: "truncated".to_owned(),
                message: "the reply hit the output token limit".to_owned(),
                hint: Some(
                    "ask for a shorter reply, or raise the model's max output tokens".to_owned(),
                ),
            });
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
        let (code, message, hint) = match finish.as_str() {
            FinishReason::STOP
            | FinishReason::LENGTH
            | FinishReason::TOOL_CALLS
            | FinishReason::ERROR => return,
            FinishReason::REFUSAL => (
                "refusal",
                "the model declined the request".to_owned(),
                "rephrase the request, or switch to a model that will answer it",
            ),
            CONTENT_FILTER_FINISH => (
                "content_filter",
                "the endpoint's content filter ended the reply".to_owned(),
                "rephrase the request to avoid the content filter, or use another provider",
            ),
            other => (
                "finish_reason",
                format!("the reply ended with {other}, which servo does not know"),
                "use a model whose endpoint returns a standard finish reason",
            ),
        };
        self.emitter.commit(CommittedPayload::Warning {
            code: code.to_owned(),
            message: self.redaction.redact_text(&message),
            hint: Some(hint.to_owned()),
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
        self.emitter.commit(CommittedPayload::Warning {
            code: "served_model".to_owned(),
            message: self.redaction.redact_text(&format!(
                "the endpoint served {model} for the requested {requested}"
            )),
            hint: Some(
                "point the model setting at the intended model, or check that the provider routes to it"
                    .to_owned(),
            ),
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
            self.emitter.commit(CommittedPayload::Warning {
                code: "prompt_cache".to_owned(),
                message: self.redaction.redact_text(&format!(
                    "the endpoint's backend changed ({previous} to {fingerprint}), so the \
                     cached prefix may not be reused"
                )),
                hint: Some(
                    "disable prompt caching in config if the endpoint keeps switching backends, or pin the request to one backend"
                        .to_owned(),
                ),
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
    /// Run one `bash` call and commit its record. A call whose arguments will not
    /// parse still gets exactly one result: the parse failure, verbatim. Answers
    /// what ends the turn here, when the call does.
    async fn run_call(&mut self, call: &ToolCall, cancel: &CancellationToken) -> Option<Verdict> {
        // A command this call runs reads the context from here, and the reply that
        // made the call is in the transcript by now.
        self.sync_context();
        let args = match self.parse_call(call) {
            Ok(args) => args,
            Err(note) => {
                let note = self.scrubbed(note);
                self.finish_tool(unrun_finished(call.call_id.clone(), note));
                return None;
            }
        };

        // The id is the reply's, not the hook's: recording a call under an id the
        // assistant message never used would leave the next request pairing a result
        // with nothing, so a hook that rewrites this one is ignored.
        let call_id = call.call_id.clone();
        let call = BashCall::new(args, call_id.clone());
        let call = self.before_tool(call, &call_id, cancel).await?;
        let args = call.args;
        // A hook can have named another shell.
        if let Err(note) = named_well(&args) {
            self.finish_tool(unrun_finished(call_id, self.scrubbed(note)));
            return None;
        }
        // Every run of the call starts from this, and only the last one's report is
        // kept.
        let state = args.shell.as_deref().map(|name| self.shells.state(name));
        if self.leaves_a_process(&args, state.as_ref()).await {
            self.finish_tool(unrun_finished(call_id, LEAVES_A_PROCESS.to_owned()));
            return None;
        }
        // After the hooks, because one of them may have rewritten the command, and
        // before anything of it starts.
        let mut permitted = match self.permit(&call_id, &args, state.as_ref(), cancel).await {
            Settled::Runs(permitted) => permitted,
            Settled::Refused(refusal) => return self.refuse(call_id, refusal),
            // Answered as interrupted, the way a call the loop skipped is.
            Settled::Cancelled => return None,
        };
        if !self.start_tool(&call_id, &args, permitted.allowed.take(), cancel) {
            return None;
        }

        // A plugin command invoked from inside this call is recorded against it.
        // The scope clears on every way out of the call, including the ones that
        // never reach an exit code.
        let Permitted {
            approved,
            commands,
            model_only,
            hardened_git,
            allowed: _,
        } = permitted;
        let policy = self.permissions.policy();
        let files = permission::file_access(&policy, &approved);
        let held = approved.clone();
        let clock = self.call_clocks.register(&call_id);
        let scope = self.settings.dispatcher.as_ref().map(|dispatcher| {
            CallScope::for_model(
                dispatcher,
                &call_id,
                cancel,
                clock.shared(),
                commands,
                model_only,
                approved,
            )
        });
        if let Some(scope) = &scope {
            scope.pictures().open(self.refuses_pictures());
        }
        let mut env = permission::command_env(
            &self.permissions,
            self.place.read_only,
            scope.as_ref().map(CallScope::env).unwrap_or_default(),
        );
        if hardened_git {
            env.extend(hardened_git_env());
        }
        let _cleanup = QuestionCleanup {
            owner: Arc::clone(&self.approvals),
            call_id: call_id.clone(),
            above: self.place.agent.as_ref().and_then(|agent| {
                let desk = self.permissions.question_desk()?;
                Some((desk.owner, call_of(agent, &call_id)))
            }),
        };

        // What the command writes goes to a frontend as it arrives. It is a
        // broadcast, never a log record: the log keeps the call's whole output in
        // its `tool.finished`, and a second copy per piece would be the same text
        // written twice.
        let pass = self.redaction.pass();
        let tap = RedactingTap::tool(&self.emitter, call_id.clone(), pass.clone());
        let handover = self.handover(&args, scope.as_ref());
        let call = ShellCall {
            soft: handover.as_ref(),
            dir: args.dir.as_deref(),
            timeout_s: args.timeout,
            files: Some(&files),
            watch_files: policy.asks_about_files(),
            env: &env,
            named: state.as_ref(),
            root: scope.as_ref().map(CallScope::root),
            ..ShellCall::new(call_id.as_str(), &args.command)
        };
        let (outcome, note) = self
            .run_escalating(
                call,
                &held,
                pass.as_ref(),
                Watch {
                    shell: &self.shell,
                    cancel,
                    live: &tap,
                    clock: Some(clock.clock()),
                    named: args.shell.as_deref(),
                    scope: scope.as_ref(),
                },
            )
            .await;
        tap.finish();

        let pictures = scope
            .as_ref()
            .map(|scope| scope.pictures().finish())
            .unwrap_or_default();

        let payload = match outcome {
            Ok(mut outcome) => {
                let after = outcome.state.take();
                let shell = self.leave_shell(args.shell.as_deref(), state, after);
                let mut payload = self
                    .ran((&call_id, &args), outcome, shell, note.as_deref(), cancel)
                    .await;
                if let CommittedPayload::ToolFinished { parts, .. } = &mut payload {
                    *parts = self.keep_pictures(pictures).await;
                }
                payload
            }
            Err(error) => unrun_finished(call_id.clone(), self.scrubbed(error.to_string())),
        };
        self.finish_tool(payload);
        // A command inside the call can be the one nobody could answer for.
        self.permissions.unanswered().map(stopped_for)
    }

    /// Whether the session has the command that looks after background jobs.
    fn has_jobs(&self) -> bool {
        let dispatcher = self.settings.dispatcher.as_ref();
        dispatcher.is_some_and(|dispatcher| dispatcher.hosts(JOB_COMMAND))
    }

    /// What a call that sets no timeout goes on as at the default one, when the session
    /// has the command that looks after jobs.
    fn handover<'a>(&self, args: &BashArgs, scope: Option<&'a CallScope>) -> Option<Handover<'a>> {
        (self.has_jobs() && args.timeout.is_none()).then(|| Handover {
            label: self.scrubbed(args.description.clone()),
            line: self.scrubbed(args.command.clone()),
            scope,
        })
    }

    /// Hold what a command left for the next one in its named shell, and say so for
    /// the record. Whether the shell was new comes with it.
    fn leave_shell(
        &mut self,
        name: Option<&str>,
        before: Option<ShellState>,
        after: Option<std::result::Result<ShellState, String>>,
    ) -> (ShellRecord, bool) {
        let Some(name) = name else {
            return (ShellRecord::default(), false);
        };
        let (state, unsaved) = match after {
            Some(Ok(state)) => (state, None),
            Some(Err(why)) => (before.unwrap_or_default(), Some(why)),
            None => (before.unwrap_or_default(), None),
        };
        let cwd = self.shell.start_dir(None, Some(&state));
        let Kept { new, replaced } = self.shells.keep(name, state);
        let record = ShellRecord::new(name, self.scrubbed(cwd.display().to_string()))
            .with_unsaved(unsaved)
            .with_replaced(replaced);
        (record, new)
    }

    /// Whether a call would leave a process running that `job` would have kept track of.
    /// Without that command there is no better way to run one.
    async fn leaves_a_process(&self, args: &BashArgs, state: Option<&ShellState>) -> bool {
        if !args.command.contains('&') && !args.command.contains("nohup") {
            return false;
        }
        let around = self.surroundings(args.dir.as_deref(), args.shell.as_deref().zip(state));
        if !around.hosted.contains_key(JOB_COMMAND) {
            return false;
        }
        let line = args.command.clone();
        tokio::task::spawn_blocking(move || crate::permissions::leaves_a_process(&line, &around))
            .await
            .unwrap_or(false)
    }

    /// Hold a line against the owner's permissions, and ask when they say to.
    async fn permit(
        &self,
        call_id: &CallId,
        args: &BashArgs,
        state: Option<&ShellState>,
        cancel: &CancellationToken,
    ) -> Settled {
        let gate = self.gate();
        let around = self.surroundings(args.dir.as_deref(), args.shell.as_deref().zip(state));
        let answers = self.permissions.follow_answers();
        let examined = gate.examine(&args.command, around.clone(), cancel).await;
        let Some(examined) = examined else {
            let policy = self.permissions.policy();
            return Settled::Runs(Permitted {
                allowed: Some(policy.allowance(AllowedBy::Mode)),
                ..Permitted::default()
            });
        };
        gate.settle(
            Asked {
                line: &args.command,
                call_id: Some(call_id),
                examined,
                rerun: false,
                around,
                subject: Subject::Line,
                answers,
            },
            cancel,
        )
        .await
    }

    /// What a line run in `dir` can reach and call, in a named shell if any.
    fn surroundings(&self, dir: Option<&str>, shell: Option<(&str, &ShellState)>) -> Surroundings {
        let settings = self.shell.settings();
        let state = shell.map(|(_, state)| state);
        // A directory that is not there fails the call when it starts, whatever
        // is decided here.
        let dir = self.shell.start_dir(dir, state);
        let usual_path = self
            .shell
            .path()
            .map(Into::into)
            .or_else(|| std::env::var_os("PATH"));
        let own_path = state.filter(|state| state.changes_path());
        let posture = self.shell.posture();
        let mut writable = posture.writable_paths;
        writable.extend(settings.temp_dir.clone());
        Surroundings {
            checkout: permission::checkout_of(&dir, &settings.workspace_root),
            workspace: permission::checkout_of(&settings.workspace_root, &settings.workspace_root),
            owners: self.permissions.checkout().map(Path::to_path_buf),
            dir,
            home: settings.home.clone(),
            writable,
            path: match own_path {
                // Without one, bash still looks in places of its own.
                Some(state) => Some(self.shell.path_in(state).unwrap_or_default().into()),
                None => usual_path.clone(),
            },
            confined: posture.sandboxed,
            hosted: self
                .settings
                .dispatcher
                .as_ref()
                .map(|dispatcher| Arc::new(dispatcher.hosted()))
                .unwrap_or_default(),
            shell: shell.map(|(name, state)| InShell {
                name: name.to_owned(),
                changed: state.changed(),
                may_alter_commands: state.may_alter_commands(),
                home: state.home(settings.home.as_deref()),
                usual_path: own_path.map(|_| usual_path.unwrap_or_default()),
            }),
        }
    }

    /// Record a call the owner's permissions refused, and say whether the run
    /// ends for it.
    fn refuse(&mut self, call_id: CallId, refusal: Refusal) -> Option<Verdict> {
        self.permissions.note_unanswered(refusal.clone());
        self.finish_tool(CommittedPayload::ToolVetoed {
            call_id,
            plugin: PERMISSIONS_ID.to_owned(),
            content: Some(permission::not_run(&refusal.reason)),
            reason: refusal.reason,
        });
        self.permissions.unanswered().map(stopped_for)
    }

    /// The arguments of a call that may run, or what the model is told instead.
    fn parse_call(&self, call: &ToolCall) -> std::result::Result<BashArgs, String> {
        // A session that was offered no tool answers a call it makes anyway with a
        // refusal, the way it answers one it cannot parse: nothing runs. One that
        // was offered the tool and told to refuse it says the same.
        if self.tools_disabled || self.tools_refused {
            Err("tools are disabled in this session; reply in text".to_owned())
        } else if call.name != BASH_TOOL_NAME {
            Err(self.not_a_tool(&call.name))
        } else {
            serde_json::from_str::<BashArgs>(&call.arguments_raw)
                .map_err(|error| format!("invalid arguments: {error}"))
                .and_then(described)
                .and_then(|args| named_well(&args).map(|()| args))
        }
    }

    /// What the model is told of a call to a tool it was not offered. A model that is
    /// told only that there is no such tool takes the command of that name for missing
    /// too, and goes on without it.
    fn not_a_tool(&self, name: &str) -> String {
        let dispatcher = self.settings.dispatcher.as_ref();
        if dispatcher.is_some_and(|dispatcher| dispatcher.hosts(name)) {
            format!(
                "Not run: `{name}` is a command, not a tool. Call the `{BASH_TOOL_NAME}` tool with \
                 `{name} <arguments>` as its `command`. `{name} --help` lists the arguments."
            )
        } else {
            format!("unknown tool {name}; only {BASH_TOOL_NAME} is available")
        }
    }

    /// `text` as the redaction boundary lets it be recorded.
    fn scrubbed(&self, mut text: String) -> String {
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut text);
        }
        text
    }

    /// Run the `ToolBefore` hooks over a call. Answers the call to run, or `None`
    /// once a hook refused it and the refusal is recorded.
    async fn before_tool(
        &mut self,
        mut call: BashCall,
        call_id: &CallId,
        cancel: &CancellationToken,
    ) -> Option<BashCall> {
        if !self.hooks.has(HookPoint::ToolBefore) {
            return Some(call);
        }
        let (edited, mut verdict) = self
            .hooks
            .run_tool_before(ToolBeforeInput::new(call), Some(cancel))
            .await;
        call = edited.call;
        if matches!(verdict, Verdict::Continue) {
            let mut payload = self.hook_payload(HookPoint::ToolBefore);
            payload.call_id = Some(call.call_id.to_string());
            payload.tool_name = Some("bash".to_owned());
            payload.tool_input = serde_json::to_value(&call.args).ok();
            verdict = self.hooks.observe(payload, Some(cancel)).await;
        }
        if let Verdict::Deny { plugin, reason } | Verdict::Block { plugin, reason } = verdict {
            let mut plugin = plugin;
            let mut reason = reason;
            if let Some(pass) = self.redaction.pass() {
                pass.text(&mut plugin);
                pass.text(&mut reason);
            }
            // A refused call never ran, so it gets no `tool.started`: what it
            // would have run is in the reply that asked for it, and the model is
            // told who refused and why.
            self.finish_tool(CommittedPayload::ToolVetoed {
                call_id: call_id.clone(),
                content: Some(format!("Not run: the hook {plugin} refused it: {reason}")),
                plugin,
                reason,
            });
            return None;
        }
        Some(call)
    }

    /// Commit `tool.started`, answering whether the command may run.
    fn start_tool(
        &self,
        call_id: &CallId,
        args: &BashArgs,
        mut allowed: Option<Allowance>,
        cancel: &CancellationToken,
    ) -> bool {
        // The hooks and the shell see the executable arguments; only the
        // recorded copy goes through redaction, so a command that needs a
        // credential can still use it while the log keeps the scrubbed text.
        let mut recorded = args.clone();
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut recorded.description);
            pass.text(&mut recorded.command);
            if let Some(entry) = allowed.as_mut().and_then(|allowed| allowed.entry.as_mut()) {
                pass.text(entry);
            }
        }

        // A turn can be interrupted while a hook has the call, and the shell runs
        // what it is given even with a token that is already cancelled. The hooks
        // are the last thing before it, so the token is read again here: the call
        // is answered as interrupted, the way one the loop skipped is.
        if cancel.is_cancelled() {
            return false;
        }

        self.emitter.commit(CommittedPayload::ToolStarted {
            call_id: call_id.clone(),
            description: recorded.description,
            command: recorded.command,
            timeout_s: self.shell.applied_timeout_s(args.timeout),
            shell: args.shell.clone(),
            allowed,
        });
        // No command runs without its start in the log: the turn stops here and
        // recovery closes the call the next time the session is opened.
        self.emitter.failure().is_none()
    }

    /// Run one call, asking to run it again when the sandbox refused it. Answers
    /// the outcome and what the model is told about an escalation.
    async fn run_escalating(
        &self,
        call: ShellCall<'_>,
        approved: &[FileRule],
        pass: Option<&RedactionPass>,
        watch: Watch<'_>,
    ) -> (std::result::Result<Outcome, ShellError>, Option<String>) {
        let outcome = watch
            .shell
            .run_with_clock_and_redaction(call, watch.cancel, Some(watch.live), pass, watch.clock)
            .await;
        if let Ok(refused) = &outcome
            && !refused.denials.is_empty()
            && !watch.cancel.is_cancelled()
            && let Some(answered) = self
                .answer_refusals(call, approved, refused.clone(), watch)
                .await
        {
            return (answered.outcome, Some(answered.note));
        }
        (outcome, None)
    }

    /// The record of a command that ran, and the text the model reads for it.
    ///
    /// The record is built from the output as the `ToolAfter` hooks left it: a hook
    /// that rewrote the text changes both what the model reads and what the log
    /// says it was told, or the two would disagree the moment it was resumed.
    async fn ran(
        &mut self,
        (call_id, args): (&CallId, &BashArgs),
        outcome: Outcome,
        (shell, shell_reset): (ShellRecord, bool),
        note: Option<&str>,
        cancel: &CancellationToken,
    ) -> CommittedPayload {
        let (mut output, annotations) = self.after_hooks(call_id, &outcome, cancel).await;
        if let Some(room) = self.place.tree.room() {
            // Nothing waits for the answer, and a panic there is not this call's.
            let _ = tokio::task::spawn_blocking(move || room.tidy()).await;
        }
        self.keep_output(&mut output, note);
        let annotations = self.keep_annotations(annotations);
        self.observe_tool_output(call_id, args, &output, cancel)
            .await;
        CommittedPayload::ToolFinished {
            call_id: call_id.clone(),
            shell_reset,
            shell,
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
            .with_binary(output.binary)
            .with_job(output.job),
            parts: Vec::new(),
            annotations,
        }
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
    ) -> (BashOutput, Vec<OutputAnnotation>) {
        let mut output = hook_output(call_id, outcome);
        let mut annotations = Vec::new();
        if self.hooks.has(HookPoint::ToolAfter) {
            let (edited, recorded, _) = self
                .hooks
                .run_tool_after_annotated(ToolAfterInput::new(output), Some(cancel))
                .await;
            output = edited.output;
            annotations = recorded;
        }
        (output, annotations)
    }

    /// What the record keeps of the hooks' annotations: their data redacted as
    /// the output is, and no more than [`MAX_ANNOTATION_BYTES`] of them as JSON
    /// for one call. One that does not fit is left out and the person is told.
    fn keep_annotations(&self, annotations: Vec<OutputAnnotation>) -> Vec<OutputAnnotation> {
        if annotations.is_empty() {
            return annotations;
        }
        let pass = self.redaction.pass();
        let mut room = MAX_ANNOTATION_BYTES;
        let mut over = None;
        let mut kept = Vec::new();
        for mut annotation in annotations {
            if let Some(pass) = &pass {
                pass.json_strings(&mut annotation.data);
            }
            let size = serde_json::to_vec(&annotation).map_or(usize::MAX, |json| json.len());
            match room.checked_sub(size) {
                Some(left) => {
                    room = left;
                    kept.push(annotation);
                }
                None => {
                    over.get_or_insert(annotation.plugin);
                }
            }
        }
        if let Some(code) = over {
            self.emitter.commit(CommittedPayload::Warning {
                code,
                message: "an output annotation was dropped: one call keeps no more than 16 KiB \
                          of them"
                    .to_owned(),
                hint: Some("emit fewer or smaller output annotations from the plugin".to_owned()),
            });
        }
        kept
    }

    ///
    /// The transcript takes the result before the record is made: a sink that
    /// records it and then unwinds would otherwise leave the log with a result
    /// the transcript never took, and the abandonment would synthesize a second
    /// one for the same call.
    fn finish_tool(&mut self, payload: CommittedPayload) {
        self.transcript.apply(&EventPayload::from(payload.clone()));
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
            self.finish_tool(CommittedPayload::ToolFinished {
                call_id: call_id.clone(),
                shell_reset: false,
                shell: ShellRecord::default(),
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
                parts: Vec::new(),
                annotations: Vec::new(),
            });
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
        self.transcript.results_after_last_reply()
    }

    fn mint(&self, prefix: &str) -> String {
        self.ids.next(prefix)
    }
}

/// The bytes `blob` names, checked against its hash: the store is on disk, where
/// something else may have changed them.
pub(crate) fn stored_attachment(store: &dyn BlobStore, blob: &BlobRef) -> Result<Vec<u8>> {
    let bytes = store
        .read(blob)
        .map_err(|error| Error::Other(format!("attachment {blob} could not be read: {error}")))?;
    if blob.as_str().strip_prefix("sha256:") != Some(sha256_hex(&bytes).as_str()) {
        return Err(Error::Other(format!(
            "attachment {blob} does not match its hash; the stored copy was changed"
        )));
    }
    Ok(bytes)
}

/// Run blocking or CPU-heavy work on the blocking pool, so the runtime's thread
/// keeps driving every other session meanwhile. A panic in `work` unwinds here.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => done,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(error) => Err(Error::Other(format!("the work did not finish: {error}"))),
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

/// What to say beside [`cache_reset_note`]: nobody has to do anything.
const CACHE_RESET_HINT: &str =
    "this costs more once, and the requests after it use the prompt cache again";

/// The sentence that says a provider's prompt cache starts cold, from the causes
/// found, or nothing when there are none.
fn cache_reset_note(causes: &[&str]) -> Option<String> {
    (!causes.is_empty()).then(|| {
        format!(
            "{}, so the next request cannot use the provider's prompt cache",
            causes.join(" and ")
        )
    })
}

/// The usage of the last reply that still measures the context: none once a
/// context edit or a model change has followed, which would leave a resumed
/// session acting on the size of a request it no longer sends. A reply that
/// reported none is passed over, as it is while the session runs.
///
/// With it comes how many context edits its request carried. An edit can be logged
/// while the reply is on its way, so where the reply stands in the log does not say;
/// a request that is not there counts as having carried none, which makes the
/// reading a stale one as soon as the log holds an edit.
pub(crate) fn standing_usage(
    events: &[servo_agent_sdk::Event],
) -> Option<(servo_agent_sdk::Usage, usize)> {
    let (req_id, usage) = events
        .iter()
        .rev()
        .take_while(|event| {
            !matches!(
                event.payload,
                EventPayload::ContextEdit { .. }
                    | EventPayload::ModelChanged { .. }
                    | EventPayload::SessionResumed { model: Some(_), .. }
                    | EventPayload::SessionResumed {
                        provider: Some(_),
                        ..
                    }
            )
        })
        .find_map(|event| match &event.payload {
            EventPayload::ModelResponse { req_id, usage, .. } if usage.input_tokens > 0 => {
                Some((req_id, *usage))
            }
            _ => None,
        })?;
    let edits = events.iter().rev().find_map(|event| match &event.payload {
        EventPayload::ModelRequest {
            req_id: asked,
            context_edits,
            ..
        } if asked == req_id => Some(*context_edits as usize),
        _ => None,
    });
    Some((usage, edits.unwrap_or(0)))
}

/// The prompt cache the last request in the log was sent under.
fn recorded_cache_key(events: &[servo_agent_sdk::Event]) -> Option<String> {
    events.iter().rev().find_map(|event| match &event.payload {
        EventPayload::ModelRequest { cache_key, .. } => cache_key.clone(),
        _ => None,
    })
}

/// What `session.created` says about a session.
///
/// Built from the settings rather than from the session, so the handle a command
/// spawns through can write it before the session's first turn.
/// The explicit efforts a session log remembers for each provider/model.
#[cfg(test)]
fn reasoning_memory(events: &[servo_agent_sdk::Event]) -> BTreeMap<ModelKey, ReasoningEffort> {
    ReasoningMemory::from_events(events).into_map()
}

pub(crate) fn identity_of(settings: &SessionSettings, prompt: &Prompt) -> CommittedPayload {
    let prompt_sha256 = sha256_hex(prompt.text().as_bytes());
    CommittedPayload::SessionCreated {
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
        system_prompt_blob: blob_ref(&prompt_sha256),
        system_prompt_sha256: prompt_sha256,
        system_prompt_layout: prompt.layout(),
        reasoning_effort: settings.reasoning_effort.clone(),
        forked_from: None,
        automation: settings.automation.clone(),
        purpose: settings.purpose.clone(),
        handed_off_from: settings.handed_off_from.clone(),
        source: settings.source,
        chat: settings.parent_id.is_none() && is_chat(&settings.cwd, &settings.session_id),
    }
}

/// Whether the log of a session says that it may not write to its project.
///
/// A record that a fork copied from its source is about the source.
#[must_use]
pub fn recorded_read_only(events: &[servo_agent_sdk::Event]) -> bool {
    let copied_through = copied_through(events);
    events.iter().any(|event| {
        matches!(event.payload, EventPayload::SessionReadOnly {})
            && event.seq().is_some_and(|seq| seq > copied_through)
    })
}

/// The one command that the session of this log can run, when it was started like that.
///
/// A record that a fork copied from its source is about the source.
#[must_use]
pub fn recorded_only_command(events: &[servo_agent_sdk::Event]) -> Option<String> {
    let copied_through = copied_through(events);
    events.iter().find_map(|event| match &event.payload {
        EventPayload::SessionOnlyCommand { command }
            if event.seq().is_some_and(|seq| seq > copied_through) =>
        {
            Some(command.clone())
        }
        _ => None,
    })
}

/// What a plugin opened the session of this log for.
#[must_use]
pub fn recorded_purpose(events: &[servo_agent_sdk::Event]) -> Option<String> {
    events.iter().find_map(|event| match &event.payload {
        EventPayload::SessionCreated { purpose, .. } => purpose.clone(),
        _ => None,
    })
}

/// The last record a fork copied from its source, or 0 for a session that is none.
pub(crate) fn copied_through(events: &[servo_agent_sdk::Event]) -> u64 {
    events
        .iter()
        .find_map(|event| match &event.payload {
            EventPayload::SessionCreated { forked_from, .. } => {
                Some(forked_from.as_ref().map_or(0, |from| from.seq))
            }
            _ => None,
        })
        .unwrap_or_default()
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

/// The model and provider `session.resumed` states. Only a choice the log did
/// not record is worth saying again: the whole point of each field is that this
/// run differs from the one that was stored, which is what `-m` or a different
/// endpoint on a resume does. Model and provider are compared on their own, so a
/// provider-only override is recorded too.
fn restated_choice(
    recorded: Option<&SessionInfo>,
    settings: &SessionSettings,
) -> (Option<String>, Option<String>) {
    match recorded {
        Some(info) => (
            (info.model != settings.model).then(|| settings.model.clone()),
            (info.provider != settings.provider).then(|| settings.provider.clone()),
        ),
        None => (None, None),
    }
}

/// Prepare the provider, or `None` when the cancel lands first.
async fn prepare_unless_cancelled(
    provider: &dyn Provider,
    cancel: &CancellationToken,
) -> Option<Result<()>> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => None,
        result = provider.prepare() => Some(result),
    }
}

/// The record of a call that ran nothing: its whole output is why.
fn unrun_finished(call_id: CallId, note: String) -> CommittedPayload {
    CommittedPayload::ToolFinished {
        call_id,
        shell_reset: false,
        shell: ShellRecord::default(),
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
        parts: Vec::new(),
        annotations: Vec::new(),
    }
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
            "invalid arguments: description is required and was empty; say what the \
                    command does in one plain sentence and call again"
                .to_owned(),
        ),
        false => Ok(args),
    }
}

/// The command that runs others in the background, where a plugin has one.
const JOB_COMMAND: &str = "job";

/// What the model is told of a call that would leave a process behind.
const LEAVES_A_PROCESS: &str = "Not run: this would leave a process running that Servo can't track or stop. \
     Use `job start -- <command>`, or add `wait` if it should finish within this call. For shell \
     syntax, use `job start -- bash -c '<command>'`.";

/// Whether a call's `shell` is a name a shell can have, or what the model is told.
fn named_well(args: &BashArgs) -> std::result::Result<(), String> {
    if args.has_valid_shell() {
        return Ok(());
    }
    Err(
        "invalid arguments: shell must be 1 to 32 lower-case letters, digits, `-`, or `_`"
            .to_owned(),
    )
}

/// The session's hooks, bound to the session they run in.
///
/// The chain is built once, before the first hook can run, so a point that is never
/// reached costs nothing and the per-plugin state a hook keeps is the session's own.
fn chain_for(settings: &SessionSettings, shell: &Shell, emitter: Emitter) -> HookChain {
    let chain = HookChain::new(
        &settings.hooks,
        &settings.hook_timeouts,
        settings.session_id.clone(),
        PathBuf::from(&settings.cwd),
        emitter,
    );
    chain.set_view(
        servo_agent_sdk::SessionView::default()
            .with_model(Some(servo_agent_sdk::ModelRef::new(
                settings.provider.clone(),
                settings.model.clone(),
            )))
            .with_api(Some(settings.api.clone()))
            .with_context_window(settings.reasoning.context_window)
            .with_depth(settings.depth),
    );
    chain.set_session_dir(settings.session_dir.clone());
    chain.set_confinement(shell);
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
    .with_job(outcome.job.clone())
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
        emitter.commit(CommittedPayload::Warning {
            code: "background_jobs".to_owned(),
            message: parts.join("; "),
            hint: Some(
                "inspect the job records under /jobs and restart the session if the guard directory is damaged"
                    .to_owned(),
            ),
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
        emitter.commit(CommittedPayload::CommandReaped {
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

/// The JSON bytes of output annotations one call may record.
const MAX_ANNOTATION_BYTES: usize = 16 * 1024;

/// The `warning` code for what attachments did to a request.
const ATTACHMENTS_WARNING: &str = "attachments";

/// The `session.warning` code for earlier thinking a model switch left out.
const THINKING_WARNING: &str = "thinking_omitted";

/// The `session.warning` code for a reasoning level nothing lists, or one the
/// endpoint rejected.
const EFFORT_WARNING: &str = "reasoning_effort";

/// How often hooks can keep one turn going.
const MAX_CONTINUED: u32 = 5;

/// The most characters of a hook's reason in a warning.
const REASON_CHARS: usize = 200;

/// Whether a reply without calls is an answer: one that was refused, filtered, or cut off
/// is not.
fn ended_well(finish: &FinishReason) -> bool {
    !(finish.is_refusal()
        || finish.is_length()
        || matches!(finish.as_str(), CONTENT_FILTER_FINISH | FinishReason::ERROR))
}

/// The ending an endpoint's content filter gives a reply it cut.
pub(crate) const CONTENT_FILTER_FINISH: &str = "content_filter";

/// The kind of input a part is and the blob it cites, when it is an attachment.
fn attachment_of(part: &ContentPart) -> Option<(Part, &BlobRef)> {
    match part {
        ContentPart::Image { blob, .. } => Some((Part::Image, blob)),
        ContentPart::Document { blob, .. } => Some((Part::Pdf, blob)),
        ContentPart::Audio { blob, .. } => Some((Part::Audio, blob)),
        _ => None,
    }
}

/// Whether a message holds an attachment that came with it, or a command's picture.
fn carries_attachment(message: &Message) -> bool {
    matches!(
        message,
        Message::User { content, .. }
            | Message::Outside { content, .. }
            | Message::Tool { content, .. }
            if content.iter().any(|part| attachment_of(part).is_some())
    )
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
                self.emitter.transient(TransientPayload::ToolOutput {
                    call_id: call_id.clone(),
                    data,
                });
            }
            TapTarget::Shell(shell_id) => {
                self.emitter.transient(TransientPayload::ShellOutput {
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

/// One kind of prose on its way through the redactor.
///
/// Every block of the kind goes through one field, so a secret split across two
/// blocks is matched as it would be in one. The price is in the labels: words
/// held back at the end of a block are shown with the first words of the next,
/// under its number. The committed reply keeps every block's own words.
#[derive(Default)]
struct StreamedProse {
    field: StreamedField,
    /// The block the newest piece named.
    block: Option<u32>,
    /// Provider data waiting to leave with the next words of that block.
    opaque: Option<ProviderOpaque>,
    /// The numbered blocks shown so far.
    numbered: BTreeSet<u32>,
    /// What the field was given, for reading what comes late beside it.
    raw: String,
    /// What came after a tool call took over from words still held back.
    late: Option<String>,
}

/// Words and provider data ready to be shown.
type Shown = Option<(String, Option<ProviderOpaque>)>;

impl StreamedProse {
    /// Move to `block`, giving the provider data still waiting for the one being
    /// left: a signature shown under another block's number would be joined to it.
    /// Whether `block` is one the stream has already moved past.
    ///
    /// A consumer joins live pieces by their number, so showing more of an
    /// earlier block would put together words the redactor never saw side by
    /// side. The committed record has the rest of it, redacted whole.
    fn returns(&self, block: Option<u32>) -> bool {
        block != self.block && block.is_some_and(|number| self.numbered.contains(&number))
    }

    fn turn_to(&mut self, block: Option<u32>) -> Option<(Option<u32>, ProviderOpaque)> {
        if block == self.block {
            return None;
        }
        let left = self.opaque.take().map(|opaque| (self.block, opaque));
        self.block = block;
        self.numbered.extend(block);
        left
    }

    fn push(
        &mut self,
        fragment: &str,
        opaque: Option<&ProviderOpaque>,
        pass: &RedactionPass,
    ) -> Shown {
        if let Some(opaque) = opaque {
            self.opaque = Some(opaque.clone());
        }
        if let Some(late) = &mut self.late {
            late.push_str(fragment);
            return self
                .opaque
                .take()
                .map(|opaque| (String::new(), Some(opaque)));
        }
        self.raw.push_str(fragment);
        if let Some(text) = self.field.push(fragment, pass) {
            return Some((text, self.opaque.take()));
        }
        if self.field.has_pending() {
            return None;
        }
        self.opaque
            .take()
            .map(|opaque| (String::new(), Some(opaque)))
    }

    /// Take a piece that nothing follows before [`finish`](Self::finish). A
    /// redactor with no stream of its own redacts the field whole there, so the
    /// cap on what it may hold mid-stream does not apply.
    fn push_last(
        &mut self,
        fragment: &str,
        opaque: Option<&ProviderOpaque>,
        pass: &RedactionPass,
    ) -> Shown {
        if self.late.is_some()
            || self.field.withheld
            || self.field.stream.is_some()
            || pass.streamer().is_some()
        {
            return self.push(fragment, opaque, pass);
        }
        if let Some(opaque) = opaque {
            self.opaque = Some(opaque.clone());
        }
        self.raw.push_str(fragment);
        self.field.pending.push_str(fragment);
        None
    }

    /// Show the words still held back, because a tool call follows them and is not
    /// to wait for the end of the reply. Any that come later are shown there.
    fn settle(&mut self, pass: &RedactionPass) -> Shown {
        if !self.field.has_pending() {
            return None;
        }
        let shown = self.finish(pass);
        self.field = StreamedField::default();
        self.late = Some(String::new());
        shown
    }

    fn finish(&mut self, pass: &RedactionPass) -> Shown {
        let opaque = self.opaque.take();
        let text = match self.late.take() {
            Some(late) => self.beside_what_was_shown(&late, pass),
            None => self.field.finish(pass),
        };
        match text {
            Some(text) => Some((text, opaque)),
            None => opaque.map(|opaque| (String::new(), Some(opaque))),
        }
    }

    /// `late` as it is redacted right after the words before it. `None` where the two
    /// hold a secret between them, half of which was shown: the committed record has
    /// the rest, redacted whole.
    fn beside_what_was_shown(&self, late: &str, pass: &RedactionPass) -> Option<String> {
        if late.is_empty() {
            return None;
        }
        let mut shown = self.raw.clone();
        pass.text(&mut shown);
        let mut whole = format!("{}{late}", self.raw);
        pass.text(&mut whole);
        whole.strip_prefix(&shown).map(str::to_owned)
    }
}

/// The ordered live stream of a reply when a redactor is active.
///
/// Reasoning precedes answer text, and both precede tool calls. Text that arrives
/// while reasoning still holds buffered bytes is deferred, so redacting one field
/// never lets a later field overtake it on screen. A tool call lets go of what the two
/// hold instead, because its arguments can take minutes to write.
#[derive(Default)]
struct StreamedReply {
    reasoning: StreamedProse,
    text: StreamedProse,
    deferred_text: Vec<TextDelta>,
    tool_calls: StreamedToolCalls,
}

impl StreamedReply {
    fn push(
        &mut self,
        req_id: &ReqId,
        delta: &ModelDelta,
        pass: &RedactionPass,
    ) -> Vec<TransientPayload> {
        let mut events = Vec::new();
        match delta {
            ModelDelta::Reasoning(ReasoningDelta {
                text,
                block,
                opaque,
                ..
            }) => {
                if self.reasoning.returns(*block) {
                    if let Some(opaque) = opaque.clone() {
                        show_thought(req_id, *block, (String::new(), Some(opaque)), &mut events);
                    }
                } else {
                    if let Some((left, opaque)) = self.reasoning.turn_to(*block) {
                        show_thought(req_id, left, (String::new(), Some(opaque)), &mut events);
                    }
                    if let Some(shown) = self.reasoning.push(text, opaque.as_ref(), pass) {
                        show_thought(req_id, self.reasoning.block, shown, &mut events);
                    }
                }
                self.release_deferred_text(req_id, pass, &mut events);
            }
            ModelDelta::Text(delta) => {
                if self.reasoning.field.has_pending() {
                    self.deferred_text.push(delta.clone());
                } else {
                    self.push_text(req_id, delta, pass, &mut events);
                }
            }
            ModelDelta::ToolCall { .. } => {
                if let Some(shown) = self.reasoning.settle(pass) {
                    show_thought(req_id, self.reasoning.block, shown, &mut events);
                }
                self.release_deferred_text(req_id, pass, &mut events);
                if let Some(shown) = self.text.settle(pass) {
                    show_text(req_id, self.text.block, shown, &mut events);
                }
                events.extend(self.tool_calls.push(req_id, delta, pass));
            }
            ModelDelta::Served(_)
            | ModelDelta::Notice { .. }
            | ModelDelta::Usage(_)
            | ModelDelta::Finish { .. } => {}
            _ => {}
        }
        events
    }

    fn push_text(
        &mut self,
        req_id: &ReqId,
        delta: &TextDelta,
        pass: &RedactionPass,
        events: &mut Vec<TransientPayload>,
    ) {
        if self.text.returns(delta.block) {
            if let Some(opaque) = delta.opaque.clone() {
                show_text(req_id, delta.block, (String::new(), Some(opaque)), events);
            }
            return;
        }
        if let Some((left, opaque)) = self.text.turn_to(delta.block) {
            show_text(req_id, left, (String::new(), Some(opaque)), events);
        }
        if let Some(shown) = self.text.push(&delta.text, delta.opaque.as_ref(), pass) {
            show_text(req_id, self.text.block, shown, events);
        }
    }

    fn release_deferred_text(
        &mut self,
        req_id: &ReqId,
        pass: &RedactionPass,
        events: &mut Vec<TransientPayload>,
    ) {
        if self.reasoning.field.has_pending() {
            return;
        }
        for delta in std::mem::take(&mut self.deferred_text) {
            self.push_text(req_id, &delta, pass, events);
        }
    }

    fn finish(&mut self, req_id: &ReqId, pass: &RedactionPass) -> Vec<TransientPayload> {
        let mut events = Vec::new();
        if let Some(shown) = self.reasoning.finish(pass) {
            show_thought(req_id, self.reasoning.block, shown, &mut events);
        }
        for delta in std::mem::take(&mut self.deferred_text) {
            if self.text.returns(delta.block) {
                continue;
            }
            if let Some((left, opaque)) = self.text.turn_to(delta.block) {
                show_text(req_id, left, (String::new(), Some(opaque)), &mut events);
            }
            if let Some(shown) = self
                .text
                .push_last(&delta.text, delta.opaque.as_ref(), pass)
            {
                show_text(req_id, self.text.block, shown, &mut events);
            }
        }
        if let Some(shown) = self.text.finish(pass) {
            show_text(req_id, self.text.block, shown, &mut events);
        }
        events
    }
}

fn show_thought(
    req_id: &ReqId,
    block: Option<u32>,
    (text, opaque): (String, Option<ProviderOpaque>),
    events: &mut Vec<TransientPayload>,
) {
    let delta = ReasoningDelta::new(text)
        .with_block(block)
        .with_opaque(opaque);
    events.extend(delta_event(req_id, &ModelDelta::Reasoning(delta)));
}

fn show_text(
    req_id: &ReqId,
    block: Option<u32>,
    (text, opaque): (String, Option<ProviderOpaque>),
    events: &mut Vec<TransientPayload>,
) {
    let delta = TextDelta::new(text).with_block(block).with_opaque(opaque);
    events.extend(delta_event(req_id, &ModelDelta::Text(delta)));
}

/// What of the tool calls streams while the redactor holds the arguments.
///
/// Arguments must be redacted as a whole document, so they stay buffered until
/// the attempt ends. The call's id and name carry no command content and can
/// still open the composing row at once, and a description written ahead of the
/// command follows as soon as it is whole, so the surface says what the call does
/// while its command arrives.
#[derive(Default)]
struct StreamedToolCalls {
    seen: BTreeMap<u32, ToolCallMeta>,
    descriptions: BTreeMap<u32, StreamedDescription>,
}

type ToolCallMeta = (Option<CallId>, Option<String>, Option<ProviderOpaque>);

/// The start of a call's arguments, up to the end of a description that comes first.
enum StreamedDescription {
    /// What was written so far of one that may still be coming.
    Writing(String),
    /// How much of the arguments it took, and how it was shown.
    Shown { len: usize, text: String },
    /// Something else came first.
    None,
}

impl StreamedDescription {
    /// Take in more of the arguments, and answer what can be shown once it can.
    fn push(&mut self, fragment: &str, pass: &RedactionPass) -> Option<String> {
        let Self::Writing(raw) = self else {
            return None;
        };
        raw.push_str(fragment);
        match leading_description(raw) {
            Leading::Unfinished => None,
            Leading::Other => {
                *self = Self::None;
                None
            }
            Leading::Ends(len) => {
                // Closed, it is a document of its own, so it is redacted the way the
                // whole one will be.
                let mut text = format!("{}}}", &raw[..len]);
                pass.arguments(&mut text);
                // A notice about what was taken out would follow the brace.
                let shown = text.strip_suffix('}').map(str::to_owned);
                *self = match &shown {
                    Some(text) => Self::Shown {
                        len,
                        text: text.clone(),
                    },
                    None => Self::None,
                };
                shown
            }
        }
    }
}

/// Whether a call's arguments start with a description.
enum Leading {
    Unfinished,
    /// The offset right after its closing quote.
    Ends(usize),
    Other,
}

fn leading_description(raw: &str) -> Leading {
    let mut rest = raw;
    for token in ["{", "\"description\"", ":", "\""] {
        rest = rest.trim_start_matches([' ', '\t', '\n', '\r']);
        match rest.strip_prefix(token) {
            Some(after) => rest = after,
            None if token.starts_with(rest) => return Leading::Unfinished,
            None => return Leading::Other,
        }
    }
    let mut escaped = false;
    for (at, byte) in rest.bytes().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return Leading::Ends(raw.len() - rest.len() + at + 1),
            _ => {}
        }
    }
    Leading::Unfinished
}

impl StreamedToolCalls {
    fn push(
        &mut self,
        req_id: &ReqId,
        delta: &ModelDelta,
        pass: &RedactionPass,
    ) -> Option<TransientPayload> {
        let ModelDelta::ToolCall {
            index,
            id,
            name,
            arguments,
            opaque,
        } = delta
        else {
            return None;
        };
        let description = arguments.as_deref().and_then(|fragment| {
            self.descriptions
                .entry(*index)
                .or_insert_with(|| StreamedDescription::Writing(String::new()))
                .push(fragment, pass)
        });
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
        if !id_changed && !name_changed && !opaque_changed && description.is_none() {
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
            arguments: description,
            opaque: if opaque_changed { opaque.clone() } else { None },
        };
        delta_event(req_id, &metadata)
    }

    /// The part of a call's arguments that has not been shown, redacted.
    fn rest(&self, index: u32, arguments: &str, pass: &RedactionPass) -> String {
        let mut whole = arguments.to_owned();
        pass.arguments(&mut whole);
        let Some(StreamedDescription::Shown { len, text }) = self.descriptions.get(&index) else {
            return whole;
        };
        if let Some(rest) = whole.strip_prefix(text.as_str()) {
            return rest.to_owned();
        }
        // Arguments that were cut off are redacted as text, which can come out
        // differently. What was shown stays, and what follows is read by itself.
        let mut rest = arguments.get(*len..).unwrap_or_default().to_owned();
        pass.text(&mut rest);
        rest
    }
}

/// The transient deltas for buffered tool calls, redacted as whole fields so a
/// secret split across provider chunks is matched before the frontend sees it.
fn redacted_tool_call_events(
    req_id: &ReqId,
    reply: &Reply,
    streamed: &StreamedToolCalls,
    pass: &RedactionPass,
) -> Vec<TransientPayload> {
    let mut events = Vec::new();
    for (index, call) in &reply.calls {
        let mut name = call.name.clone();
        pass.optional(&mut name);
        let arguments = streamed.rest(*index, &call.arguments, pass);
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

fn delta_event(req_id: &ReqId, delta: &ModelDelta) -> Option<TransientPayload> {
    let (block, reasoning, text, tool_call_delta, opaque) = match delta {
        // A delta that carries only structured entries has no thought to draw,
        // and an empty one is a blank row on a surface.
        ModelDelta::Reasoning(ReasoningDelta {
            text, opaque: None, ..
        }) if text.is_empty() => return None,
        ModelDelta::Reasoning(ReasoningDelta {
            text,
            block,
            opaque,
            ..
        }) => (*block, Some(text.clone()), None, None, opaque.clone()),
        // Who served the reply is a fact for the committed record, not something
        // a surface draws as it streams.
        ModelDelta::Served(_) | ModelDelta::Notice { .. } => return None,
        ModelDelta::Text(TextDelta {
            text,
            block,
            opaque,
            ..
        }) => (*block, None, Some(text.clone()), None, opaque.clone()),
        ModelDelta::ToolCall {
            index,
            id,
            name,
            arguments,
            opaque,
        } => (
            None,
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
        ModelDelta::Usage(_) | ModelDelta::Finish { .. } => return None,
        _ => return None,
    };
    Some(TransientPayload::ModelDelta {
        req_id: req_id.clone(),
        block,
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
        /// The request, while its failure is not in the log yet. `None` when nothing
        /// was sent.
        sent: Option<Sent>,
    },
    /// A `ModelRequest` hook ended the turn before the model was asked.
    Stopped(Verdict),
}

/// What ends a run for a question nobody could answer.
fn stopped_for(refusal: Refusal) -> Verdict {
    Verdict::Stop {
        plugin: PERMISSIONS_ID.to_owned(),
        reason: refusal.reason,
        kind: Some(StopKind::new(StopKind::PERMISSION)),
        hint: Some(
            "change the entry or mode that asked for it, or run without --on-ask fail".to_owned(),
        ),
    }
}

/// Who ended the turn, when a plugin did.
fn stopped_by(verdict: &Verdict) -> Option<StoppedBy> {
    match verdict {
        Verdict::Stop {
            plugin,
            reason,
            kind,
            hint,
        } => {
            let mut stopped_by = StoppedBy::new(plugin.clone(), reason.clone());
            stopped_by.kind.clone_from(kind);
            stopped_by.hint.clone_from(hint);
            Some(stopped_by)
        }
        Verdict::Continue
        | Verdict::Deny { .. }
        | Verdict::Allow { .. }
        | Verdict::Ask { .. }
        | Verdict::Block { .. } => None,
    }
}

/// A sink failure that has to reach the person running the turn.
///
/// The turn is not closed: the log cannot take a `turn.finished` it would trust
/// either, so the session stops mid-turn and recovery finishes it the next time
/// the session is opened.
pub(crate) fn store_error(error: SinkError) -> Error {
    Error::Other(format!("the session log could not be written: {error}"))
}

/// One block of a reply as it is assembled from deltas.
#[derive(Clone, Debug)]
enum ReplyBlock {
    Reasoning {
        number: Option<u32>,
        text: String,
        opaque: Option<ProviderOpaque>,
    },
    Text {
        number: Option<u32>,
        text: String,
        opaque: Option<ProviderOpaque>,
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
    /// The field the reasoning arrived in, when all of it came from somewhere
    /// other than `reasoning_content`.
    reasoning_field: Option<ReasoningField>,
    /// The structured entries that came with the reasoning, in arrival order.
    reasoning_details: Option<Vec<serde_json::Value>>,
    /// Who the endpoint said served the reply. Event-only: it never reaches the
    /// transcript or the parsed-reply blob.
    served: Option<servo_agent_sdk::ServedBy>,
    calls: BTreeMap<u32, PartialCall>,
    finish: Option<FinishReason>,
    usage: Usage,
    /// How many context edits the request it answers carried.
    context_edits: usize,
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
            reasoning_field: None,
            reasoning_details: None,
            served: None,
            calls: BTreeMap::new(),
            finish: None,
            usage: Usage::default(),
            context_edits: 0,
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
                        // Wraps, because an endpoint can use the last index there is.
                        candidate = candidate.wrapping_add(1);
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
    /// Whether nothing of it arrived.
    fn is_empty(&self) -> bool {
        self.blocks.is_empty() && self.calls.is_empty()
    }

    fn apply(&mut self, delta: ModelDelta) {
        match delta {
            ModelDelta::Reasoning(ReasoningDelta {
                text,
                block,
                opaque,
                details,
                field,
                ..
            }) => {
                // Marked only when every fragment carried the mark: one fragment
                // of `reasoning_content` makes the whole thought that.
                if !text.is_empty() {
                    let first = !self.blocks.iter().any(|block| {
                        matches!(block, ReplyBlock::Reasoning { text, .. } if !text.is_empty())
                    });
                    self.reasoning_field = if first {
                        field
                    } else {
                        self.reasoning_field.and(field)
                    };
                }
                if let Some(details) = details {
                    crate::reasoning_details::append(
                        self.reasoning_details.get_or_insert_with(Vec::new),
                        details,
                    );
                }
                // Entries alone make no block: with no text and nothing opaque
                // there is no thought to draw or send back.
                if text.is_empty() && opaque.is_none() {
                    return;
                }
                if let Some(ReplyBlock::Reasoning {
                    text: last,
                    opaque: last_opaque,
                    ..
                }) = self.joined(block, true)
                {
                    last.push_str(&text);
                    if opaque.is_some() {
                        *last_opaque = opaque;
                    }
                } else {
                    self.blocks.push(ReplyBlock::Reasoning {
                        number: block,
                        text,
                        opaque,
                    });
                }
            }
            ModelDelta::Served(served) => self.served = Some(served),
            ModelDelta::Text(TextDelta {
                text,
                block,
                opaque,
                ..
            }) => {
                if let Some(ReplyBlock::Text {
                    text: last,
                    opaque: last_opaque,
                    ..
                }) = self.joined(block, false)
                {
                    last.push_str(&text);
                    if opaque.is_some() {
                        *last_opaque = opaque;
                    }
                } else {
                    self.blocks.push(ReplyBlock::Text {
                        number: block,
                        text,
                        opaque,
                    });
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

    /// The block a piece joins: the one of its kind with its number, wherever
    /// that is, or with no number the newest block when it is of that kind.
    fn joined(&mut self, number: Option<u32>, thought: bool) -> Option<&mut ReplyBlock> {
        let fits = |block: &ReplyBlock| match block {
            ReplyBlock::Reasoning { number: own, .. } => {
                thought && number.is_none_or(|number| *own == Some(number))
            }
            ReplyBlock::Text { number: own, .. } => {
                !thought && number.is_none_or(|number| *own == Some(number))
            }
            ReplyBlock::ToolCall { .. } => false,
        };
        match number {
            Some(_) => self.blocks.iter_mut().rev().find(|block| fits(block)),
            None => self.blocks.last_mut().filter(|block| fits(block)),
        }
    }

    /// The blocks in the order the model produced them.
    fn blocks(&self) -> Vec<AssistantBlock> {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                ReplyBlock::Reasoning { text, opaque, .. } => {
                    Some(AssistantBlock::reasoning(text.clone(), opaque.clone()))
                }
                ReplyBlock::Text { text, opaque, .. } => Some(AssistantBlock::Text(
                    TextBlock::new(text.clone()).with_opaque(opaque.clone()),
                )),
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
                ReplyBlock::Text { text, .. } => Some(text.as_str()),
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
