//! The servo agent harness: the fixed loop, sessions, the command runtime, the
//! system prompt, and the built-in providers and local executor.
//!
//! Nothing in this crate knows about a frontend. Surfaces (the terminal app, the
//! future desktop app, the headless `run` subcommand) drive a session through a
//! single handle, which is the only entry point the harness exposes.
//!
//! The design lives in `spec/ARCHITECTURE.md`; this crate holds the module layout,
//! the configuration loader, the plugin loader, the system prompt builder, the
//! local executor and shell manager, the `chat_completions`, `messages`, `responses`,
//! `generate_content`, and `interactions` encoders, and the retry wrapper so far.

mod accounts;
pub use accounts::*;
mod actor;
pub mod admin;
mod agents;
pub use agents::*;
mod aside;
mod ask_model;
pub use ask_model::*;
mod ask_user;
mod attached_env;
pub use attached_env::*;
mod attachment;
mod attention;
mod background;
pub use background::*;
mod backup;
pub mod browse;
mod changed_messages;
mod changes;
pub use changes::*;
mod child;
pub use child::*;
mod clock;
pub use clock::*;
mod config;
pub mod connection;
mod decision;
mod dispatch;
mod durable;
mod env;
pub use env::*;
mod events;
mod exec;
pub mod export;
mod external_command;
pub use external_command::*;
mod fold;
mod fork;
pub use fork::*;
mod grants;
pub use grants::*;
mod handoff;
mod hash;
pub use hash::*;
mod hooks;
pub mod host;
mod id;
pub use id::*;
mod image_command;
mod inspect;
mod keyed;
mod logging;
pub use logging::*;
mod metering;
mod names;
pub use names::*;
mod observation;
mod outside;
pub use outside::*;
mod others;
mod own_model;
mod own_text;
pub use own_model::*;
pub mod packages;
mod parallel;
mod past;
mod permissions;
mod plugins;
pub use plugins::*;
mod prompt;
mod provider;
mod queue;
mod reasoning_details;
mod recover;
pub use recover::*;
mod redact;
pub use redact::*;
mod replay;
pub use replay::*;
mod response;
pub use response::*;
mod retry;
pub use retry::*;
mod review;
pub use review::*;
mod sealed;
pub mod search;
mod session;
mod shell;
mod side_request;
mod socket;
pub use socket::private_listener;
mod spending;
mod steer;
pub mod storage;
mod store;
mod supervisor;
mod telemetry;
pub use telemetry::*;
mod title;
pub use title::*;
mod titler;
mod tree;
pub use tree::*;
mod trust;
mod unsettled;
mod view;
mod wake;
pub use wake::*;
mod warn_once;
mod workspaces;
pub use workspaces::*;

#[cfg(feature = "fuzz")]
pub mod fuzz_api;

pub use actor::{Closer, Held, LastTurn, Started, start};
pub use attachment::part as attachment_part;
pub use config::{
    AVAILABLE_APIS, AVAILABLE_LOG_LEVELS, AppConfig, BackupSwitch, Backups, BashConfig,
    BudgetsConfig, CHOSEN_BY_SERVO, CacheMode, CatalogProvider, CommandRule, Config,
    ConfigDiagnosis, ConfigDiagnosisSettings, ConfigEdit, ConfigError, ConfigLayerDiagnosis,
    ConfigLayerState, Cutoff, DEFAULT_API, DEFAULT_SANDBOX_MODE, Endpoint, FactSource, GuardedFile,
    KeySource, KnownFacts, LINUX_SANDBOX_MODE, LoadedConfig, LogLevel, LoggingConfig,
    MACOS_SANDBOX_MODE, MODELS_DEV_MAX_AGE, MODELS_DEV_URL, MODELS_DEV_URL_VARIABLE,
    ModelCapabilities, ModelCatalog, ModelFacts, ModelListing, ModelListings, ModelProfile,
    ModelRoles, NotifyDetached, OnAskDetached, OnDisconnect, OtlpConfig, OtlpProtocol, OverLimit,
    PARTS_CAPABILITIES_HINT, PRESETS, Part, PermissionsConfig, Preset, ProjectConfigPolicy,
    ProjectTrustGate, PromptSetup, ProviderCapabilities, ProviderConfig, ProviderDiagnosis,
    REASONING_CAPABILITIES_HINT, ReasoningCapabilities, ReasoningProfile, RequestKnobs,
    RequestParam, ResolvedModel, ResponseFormat, ReviewerModel, RoleDiagnosis, RuntimeSelection,
    SYSTEMONE_API, SandboxConfig, SandboxSetup, SessionConfig, SessionMessageMode, SessionMessages,
    Sources, StorageConfig, StoredKey, TelemetryConfig, ToolChoice, TrustConfig, TrustDenyBehavior,
    TuiConfig, TuiStart, UpdateConfig, add_project_hook, add_project_rule, approve_plugin_entry,
    are_default_dirs, change_package, check_linux_sandbox, default_sandbox_mode,
    diagnose as diagnose_config, draft_project_hook, draft_project_rule, edit_plugin_setting,
    edit_project_key, forget_package, grant_to_package, in_repository, is_sandbox_missing,
    list_themes, load, load_app_config, load_packages_config, load_permissions_config,
    load_prompt_config_report, load_sandbox_config, load_session_config, load_theme,
    load_tui_config, load_with, load_with_report, packages_key, project_config_files,
    refresh_models_dev, replace_file, set_package_disabled, set_plugin_disabled, theme_files,
    write_project_part,
};
pub use config::{
    KeyOwner as ConfigKeyOwner, LayerRule as ConfigLayerRule, NewProvider,
    Override as ConfigOverride, PluginsCheck, ResolvedSetting, UserConfig, add_provider,
    applies as config_applies, changed_keys as changed_config_keys, check_provider_name,
    check_user_settings, config_json_schema, key_text as config_key_text,
    locate_key as locate_config_key, parse_jsonc, parse_key as parse_config_key,
    parse_value as parse_config_value, read_user_config, remove_provider, replace_user_config_if,
    resolved_value as resolved_config_value, save_plugin_settings, set_default_model,
    set_provider_key, set_user_key_if as set_user_config_key_if,
    set_user_keys_if as set_user_config_keys_if, settings as config_settings,
    unset_user_key_if as unset_user_config_key_if, user_file_setting,
    written_key as written_config_key,
};
pub use dispatch::{DispatchError, Dispatcher, read_path_ahead};
pub use events::{DiscardEvents, Emitter, EventSink, FANOUT_CAPACITY, Fanout, SinkError};
pub use exec::{HeldExecutors, Hold, Holding, LocalExecutor, MakeHeld, Offline};
pub use fold::{fold, tool_result_text};
pub use hooks::{
    DEFAULT_HOOK_TIMEOUT, HandlerFault, HandlersRun, HookChain, HookFaults, Verdict, run_handlers,
};
pub use others::closing;
pub use permissions::{
    ExplainedPart, Explanation, Inherited, Lineage, PermissionPlace, Permissions,
    explain_permissions,
};
pub use prompt::{
    BASE_PROMPT_MAX_TOKENS, CORE_BASE, CORE_ENVIRONMENT, CORE_INDEX, HostBlock, INDEX_ORDER,
    IndexEntry, Prompt, SYSTEM_PROMPT_WARN_HINT, SYSTEM_PROMPT_WARN_LIMIT, Said, Size,
    estimate_tokens, render, render_with, render_with_blocks,
};
pub use provider::ReadLimitsIn;
pub use provider::{
    ChatCompletions, ChatCompletionsFactory, ConfiguredProviders, GenerateContentFactory,
    InteractionsFactory, KeyVerdict, MessagesFactory, Probe, ProbeAnswer, ProbeOutcome,
    ProbeReport, ProbeSubject, ProviderCheck, ResponsesFactory, SystemOneFactory, check_provider,
    create_provider, is_loopback_url, keep_listing, model_list_is_public, resolve_key,
    running_locally,
};
pub use servo_agent_plugin_sdk::{
    Attachment, AttachmentError, AttachmentKind, MAX_ATTACHMENT_BYTES,
};
pub use servo_agent_plugin_sdk::{ReapedRecord, SessionInfo, SessionSnapshot, TurnRecord};
pub use session::{
    AnswerCheck, AnswerForm, BackupSummarizer, BlobStore, HandedBackground, HeldRun, Identity, Ids,
    LastReply, ModelChoice, OffersAsked, Providers, RefreshedPermissions, ResumeFindings,
    SCHEMA_VERSION, Session, SessionRefresh, SessionRefresher, SessionSettings, Turn,
    recorded_hold, recorded_only_command, recorded_purpose, recorded_read_only,
};
pub use shell::{
    BASH_ENV, DEFAULT_GRACE, DRAIN, Outcome, OutputTap, Reconciled, SESSION_ENV, Shell, ShellCall,
    ShellError, ShellSettings, ShellState, Stop, Truncation, command_env, result_header,
};
#[cfg(any(test, feature = "testing"))]
pub use socket::Strangers;
pub use store::{
    BIN_DIR, BLOBS_DIR, DROPPED_FILE, EVENTS_FILE, ForkPlace, ForkPoint, LOCK_FILE, Listed,
    LockedDir, META_FILE, ModelInUse, NewChat, NewSession, OUTPUTS_DIR, OpenSession, RUN_DIR,
    SessionIndex, SessionStore, Skipped, StoreError, TurnLock, UnsavedRun, chats_folder,
    copy_files, is_chat, is_in_chats,
};
#[cfg(any(test, feature = "testing"))]
pub use trust::project_walks;
pub use trust::{
    PendingSearch, ProjectApproval, ProjectContent, ProjectRoot, ProjectTrust, ProjectWalk,
    RunTrust, Standing, TRUST_FILE, TRUST_VERSION, TrustError, TrustReview, TrustStore,
};
pub use unsettled::OwnerRequest;
pub use view::StoredConversation;
