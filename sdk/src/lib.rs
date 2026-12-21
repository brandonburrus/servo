//! Everything servo shares with a plugin: the `Plugin` contract, the wire types
//! every boundary speaks, and the colours the terminal surfaces draw with.
//!
//! This crate is MIT so third-party plugins can depend on it freely (see
//! `spec/adr/0010-publishable-crates.md`). The contract is specified in
//! `spec/tech/plugin-system.md` and the wire schemas in `spec/tech/protocols.md`.
//!
//! The modules at this root are the seams; [`protocol`] holds the serializable
//! types those seams carry, and [`palette`] the visual tokens both terminal
//! surfaces read. The root re-exports all three, so a plugin author writes
//! `servo_agent_sdk::Event` rather than picking a submodule.
//!
//! The crate only declares the seams. A plugin states who it is in a [`Manifest`],
//! registers through [`Plugin::register`] into a [`Registry`], and the host freezes
//! what came back. The contributions here are the ones a session can run on today:
//! the loop cannot make a model call without a [`Provider`], cannot run `bash`
//! without an [`Executor`], cannot start a session without a system prompt, and
//! cannot be observed or interrupted mid-turn except through a [`Hook`].
//!
//! A person reaches all of that through a [`Frontend`], which opens a session
//! through a [`SessionManager`], drives it through its [`SessionHandle`], and routes
//! the `/name` lines typed at it to the [`SlashCommand`]s the build registered.

mod admin;
mod background;
mod command;
mod context;
mod error;
mod executor;
mod extensions;
mod frontend;
mod hooks;
#[cfg(feature = "host")]
pub mod host;
mod manager;
mod manifest;
pub mod paths;
mod plugin;
mod pricing;
#[cfg(unix)]
mod process;
mod prompt;
mod provider;
pub mod redaction;
mod sandbox;
mod secrets;
mod session;
pub mod signals;
mod tokens;

pub mod palette;
pub mod protocol;

pub use futures::stream::BoxStream;
pub use tokio_util::sync::CancellationToken;

pub use admin::{
    ConfigApply, ConfigChange, ConfigEntry, HookListing, PluginAdornmentListing, PluginApply,
    PluginContributionsListing, PluginListing, PluginPromptListing, PluginRuntimeView,
    PluginToggle, SettingChange, SettingEdit, SettingEditReport, ThemeEntry, ThemeList,
};
pub use background::{
    BackgroundProcesses, BackgroundState, BackgroundStatus, BackgroundUnverified, BackgroundWake,
    BackgroundWakeEvent, BackgroundWakeListener, DEFAULT_BACKGROUND_LOG_CAP,
};
pub use command::{Command, CommandIo, CommandSpec, Invocation, QuestionHost};
pub use context::{
    ContextEntry, ContextInfo, ContextPolicy, EDIT_CONTEXT_POLICY_ID, EditContextPolicy,
    IDENTITY_CONTEXT_POLICY_ID, IdentityContextPolicy, Summary, pinned_ids, removed_ids, summaries,
};
pub use error::{
    Error, ErrorCode, ErrorEnvelope, PluginError, ProviderError, Result, SecretError, SessionError,
};
pub use executor::{
    ExecChild, Executor, ExecutorInfo, ExitStatus, ProcessSignal, Reaped, Signal, SpawnSpec, Stdin,
};
pub use frontend::{
    CommandDoc, CommandLevel, Frontend, FrontendHost, FrontendServices, FrontendStart, PickItem,
    PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan, SlashCommand,
    SlashCommandEntry, SlashCommandOptions, SubmitWhileRunning, TranscriptVerbosity,
};
pub use hooks::{
    BashCall, BashOutput, EndReason, FaultPolicy, HookPhase, ModelRef, ModelRequestAnswer,
    ModelRequestHook, ModelRequestInput, ModelRequestPatch, ModelResponseAnswer, ModelResponseHook,
    ModelResponseInput, RedactFn, RegisteredHook, SessionCtx, SessionEndAnswer, SessionEndHook,
    SessionEndInput, SessionStartAnswer, SessionStartHook, SessionStartInput, SessionView,
    ToolAfterAnswer, ToolAfterHook, ToolAfterInput, ToolAfterPatch, ToolBeforeAnswer,
    ToolBeforeHook, ToolBeforeInput, ToolBeforePatch, TurnStartAnswer, TurnStartHook,
    TurnStartInput, UserMessageAnswer, UserMessageHook, UserMessageInput, UserMessagePatch, WarnFn,
};
pub use manager::{
    ConfigAdmin, CreateOpts, ForkOpts, Forked, ListFilter, Listing, Opened, Placed, PluginAdmin,
    Presentation, ResumeOpts, ResumeTarget, SessionManager, SessionSurfaces, Sessions,
    StartupAnswer, StartupQuestion, ThemeAdmin, WorktreeAdmin, WorktreeChoice, WorktreeRemoved,
};
pub use manifest::{
    API_VERSION, ApiVersionError, MIN_API_VERSION, Manifest, NarrowCheck, NarrowRule,
    PluginPriority, negotiate_api_version,
};
pub use palette::{Paint, Palette, Role, Tone};
pub use paths::{
    BIN_DIR, BLOBS_DIR, CACHE_DIR, CONFIG_FILE, CREDENTIALS_FILE, DEFAULT_READ_DENY, DROPPED_FILE,
    EVENTS_FILE, HISTORY_DIR, JOBS_DIR, KEYBINDS_FILE, LOCK_FILE, LOGS_DIR, META_FILE, OUTPUTS_DIR,
    PLUGIN_STATE_DIR, PROJECT_FILE, REAPED_FILE, RUN_DIR, SECRETS_FILE, SERVO_HOME_DIR,
    SERVO_HOME_PROTECTED, SESSION_RUN_DIR, SESSION_STATE_DIRS, SESSION_STATE_FILES,
    SESSION_TMP_DIR, SESSIONS_DIR, THEMES_DIR, TRUST_FILE, default_read_deny, resolve_read_deny,
};
pub use plugin::{
    BuildInfo, CommandEntry, ConfigScope, Contributions, ExternalCommand, HostContext, Plugin,
    PluginConfig, PluginWarning, ProjectApproval, Registered, RegisteredCommand,
    RegisteredContextPolicy, RegisteredExecutor, RegisteredExternalCommand, RegisteredFrontend,
    RegisteredPrompt, RegisteredPromptAdornment, RegisteredProvider, RegisteredRedactor,
    RegisteredSecretStore, RegisteredSlashCommand, Registry, SettingsLayer,
};
pub use pricing::{CacheRates, PriceCatalog, PriceTable, Pricing, PricingError, Rates, Tier};
#[cfg(unix)]
pub use process::ProcessExecutor;
pub use prompt::PromptContribution;
pub use protocol::*;
pub use provider::{EndpointSecrets, Provider, ProviderEndpoint, ProviderFactory, redacted_url};
pub use sandbox::{
    AuditSink, DEFAULT_ENV_ALLOW, ExecutorContext, ExecutorFactory, HostPort, NetworkDenial,
    NetworkMode, NetworkPolicy, SandboxPosture, TextRedactor, default_env_allow, env_allowed,
};
#[cfg(feature = "host")]
pub use secrets::SecretsSlot;
pub use secrets::{
    Redaction, RedactionStream, Redactor, SecretEntry, SecretStore, SecretValue, SecretsHandle,
    StreamRedaction,
};
pub use session::{
    ApprovalReport, ChildSpec, CommandFilter, DEFAULT_MAX_DEPTH, Delivery, EventStream, ModelInfo,
    ModelRole, ReasoningInfo, ReloadReport, ReplyEnd, SessionDriver, SessionHandle, SessionOps,
    SessionRef, Spawned, StreamItem, TurnOutcome,
};
pub use tokens::estimate_tokens;
