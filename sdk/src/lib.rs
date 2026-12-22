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
mod frontend;
mod hooks;
mod manager;
mod manifest;
mod plugin;
mod pricing;
#[cfg(unix)]
mod process;
mod prompt;
mod provider;
mod sandbox;
mod secrets;
mod session;
mod status;

pub mod palette;
pub mod protocol;

pub use futures::stream::BoxStream;
pub use tokio_util::sync::CancellationToken;

pub use admin::{
    ConfigApply, ConfigChange, ConfigEntry, HookListing, PluginAdornmentListing, PluginApply,
    PluginContributionsListing, PluginListing, PluginPromptListing, PluginRuntimeView,
    PluginStatusListing, PluginToggle, SettingChange, SettingEdit, SettingEditReport, ThemeEntry,
    ThemeList,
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
pub use error::{ApiError, Error, Result};
pub use executor::{
    ExecChild, Executor, ExecutorInfo, ExitStatus, ProcessSignal, Reaped, Signal, SpawnSpec, Stdin,
};
pub use frontend::{
    CommandDoc, CommandLevel, Frontend, FrontendServices, FrontendStart, Page, PageContent,
    PageDetail, PageRow, PickItem, PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot,
    PromptAdornmentSpan, SlashCommand, SubmitWhileRunning, TranscriptVerbosity,
};
pub use hooks::{
    BashCall, BashOutput, ElicitationOutcome, ElicitationRequest, EndReason, Hook, HookEvent,
    HookOutcome, HookPayload, HookRunner, ModelRef, RedactFn, RegisteredHook, SessionCtx,
    SessionState, WarnFn,
};
pub use manager::{
    CreateOpts, ForkOpts, Forked, ListFilter, Listing, Opened, Placed, Presentation, ResumeOpts,
    ResumeTarget, SessionManager, StartupAnswer, StartupQuestion, WorktreeChoice, WorktreeRemoved,
};
pub use manifest::{API_VERSION, Manifest};
pub use palette::{Paint, Palette, Role, Tone};
pub use plugin::{
    BuildInfo, ConfigScope, Contributions, ExternalCommand, HostContext, Plugin, PluginConfig,
    PluginWarning, RegisteredCommand, RegisteredContextPolicy, RegisteredExecutor,
    RegisteredExternalCommand, RegisteredFrontend, RegisteredPrompt, RegisteredPromptAdornment,
    RegisteredProvider, RegisteredRedactor, RegisteredSecretStore, RegisteredSlashCommand,
    RegisteredStatus, Registry, SettingsLayer,
};
pub use pricing::{CacheRates, PriceCatalog, PriceTable, Pricing, PricingError, Rates, Tier};
#[cfg(unix)]
pub use process::ProcessExecutor;
pub use prompt::{InstructionSource, PromptContribution};
pub use protocol::*;
pub use provider::{Provider, ProviderEndpoint, ProviderFactory, redacted_url};
pub use sandbox::{
    AuditSink, ExecutorContext, ExecutorFactory, HostPort, NetworkDenial, NetworkMode,
    NetworkPolicy, SandboxPosture, TextRedactor,
};
pub use secrets::{
    Redaction, Redactor, SecretEntry, SecretStore, SecretValue, SecretsHandle, StreamRedaction,
};
pub use session::{
    ApprovalReport, ChildSpec, CommandFilter, DEFAULT_MAX_DEPTH, Delivery, EventStream,
    InspectedMessage, Inspection, ModelInfo, ModelRole, PLUGIN_STATE_DIR, PromptReport, PromptSize,
    ReasoningInfo, ReloadReport, ReplyEnd, SessionHandle, Spawned, StoredRecord, StreamItem,
    TurnOutcome,
};
pub use status::StatusContribution;
