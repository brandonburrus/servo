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
//! through a [`Sessions`], drives it through its [`SessionHandle`], and routes
//! the `/name` lines typed at it to the [`SlashCommand`]s the build registered.

/// `with_<field>` builders for the fields a `#[non_exhaustive]` type's `new` or
/// `Default` leaves unset. Declared first so every module below can use it.
#[cfg(any(feature = "plugin", feature = "protocol"))]
macro_rules! with_fields {
    ($($(#[$meta:meta])* $name:ident => $field:ident: $ty:ty),+ $(,)?) => {$(
        #[doc = concat!("The same value with `", stringify!($field), "` set.")]
        $(#[$meta])*
        #[must_use]
        pub fn $name(mut self, $field: $ty) -> Self {
            self.$field = $field;
            self
        }
    )+};
}

#[cfg(feature = "plugin")]
mod admin;
#[cfg(feature = "plugin")]
mod agent_sources;
#[cfg(feature = "plugin")]
mod agents;
#[cfg(feature = "plugin")]
mod assignment;
#[cfg(feature = "plugin")]
mod attachment;
#[cfg(feature = "protocol")]
mod attention;
#[cfg(feature = "plugin")]
mod auto_merge;
#[cfg(feature = "plugin")]
mod automation;
#[cfg(feature = "plugin")]
mod background;
#[cfg(feature = "plugin")]
mod base_env;
#[cfg(feature = "plugin")]
mod browser;
#[cfg(feature = "plugin")]
mod browsing;
#[cfg(feature = "plugin")]
pub mod changes;
#[cfg(feature = "plugin")]
mod closed_files;
#[cfg(feature = "plugin")]
mod command;
#[cfg(feature = "plugin")]
mod confined;
#[cfg(feature = "plugin")]
mod context;
#[cfg(feature = "plugin")]
mod context_sources;
#[cfg(feature = "plugin")]
mod diagram;
#[cfg(feature = "plugin")]
mod dictation;
#[cfg(feature = "protocol")]
mod error;
#[cfg(feature = "plugin")]
mod events;
#[cfg(feature = "plugin")]
mod executor;
#[cfg(feature = "plugin")]
mod extensions;
#[cfg(feature = "plugin")]
pub mod framing;
#[cfg(feature = "plugin")]
mod frontend;
#[cfg(feature = "plugin")]
mod github;
#[cfg(feature = "plugin")]
mod given;
mod grouping;
#[cfg(feature = "plugin")]
pub mod handoff;
#[cfg(all(unix, feature = "helpers"))]
pub mod helpers;
#[cfg(feature = "plugin")]
mod home;
#[cfg(feature = "plugin")]
mod hook_sources;
#[cfg(feature = "plugin")]
mod hooks;
#[cfg(feature = "host")]
pub mod host;
#[cfg(feature = "plugin")]
mod hosted;
#[cfg(feature = "plugin")]
mod import;
#[cfg(feature = "plugin")]
mod inputs;
#[cfg(feature = "plugin")]
mod inspection;
#[cfg(feature = "plugin")]
mod jobs;
pub mod json;
#[cfg(feature = "plugin")]
pub mod kept;
#[cfg(feature = "plugin")]
mod library;
#[cfg(feature = "plugin")]
mod lines;
#[cfg(feature = "plugin")]
mod manager;
#[cfg(feature = "plugin")]
mod manifest;
#[cfg(feature = "plugin")]
mod mcp_sources;
#[cfg(feature = "plugin")]
mod memory_store;
#[cfg(feature = "plugin")]
mod mention;
#[cfg(feature = "plugin")]
mod name_source;
#[cfg(feature = "protocol")]
mod names;
#[cfg(feature = "plugin")]
mod offers;
#[cfg(feature = "plugin")]
mod opening_text;
#[cfg(feature = "plugin")]
mod outside;
#[cfg(feature = "plugin")]
mod own_model;
#[cfg(feature = "plugin")]
pub mod packages;
#[cfg(feature = "plugin")]
mod page_actions;
#[cfg(feature = "plugin")]
mod past;
#[cfg(feature = "plugin")]
pub mod paths;
#[cfg(feature = "plugin")]
mod permissions;
#[cfg(feature = "plugin")]
mod plugin;
#[cfg(feature = "pricing")]
mod pricing;
#[cfg(all(feature = "process", unix))]
mod process;
#[cfg(feature = "plugin")]
mod programs;
#[cfg(feature = "plugin")]
mod prompt;
#[cfg(feature = "plugin")]
mod provider;
#[cfg(feature = "plugin")]
mod providers;
#[cfg(feature = "plugin")]
pub mod redaction;
#[cfg(feature = "plugin")]
pub mod resume;
#[cfg(feature = "plugin")]
mod review;
#[cfg(feature = "plugin")]
mod rows;
#[cfg(feature = "plugin")]
mod sandbox;
#[cfg(feature = "schema")]
mod schema;
#[cfg(feature = "plugin")]
mod secrets;
#[cfg(feature = "plugin")]
mod service;
#[cfg(feature = "plugin")]
mod session;
#[cfg(feature = "plugin")]
pub mod signals;
#[cfg(feature = "plugin")]
mod skill_sources;
#[cfg(feature = "plugin")]
mod snippet;
#[cfg(feature = "plugin")]
mod spend;
#[cfg(feature = "plugin")]
pub mod spending;
#[cfg(feature = "plugin")]
mod status;
#[cfg(feature = "plugin")]
mod storage;
#[cfg(feature = "protocol")]
mod telling;
#[cfg(feature = "testing")]
pub mod testing;
#[cfg(feature = "plugin")]
mod theme;
#[cfg(feature = "plugin")]
mod tokens;
#[cfg(all(unix, feature = "files"))]
mod unlinked;
#[cfg(feature = "plugin")]
mod update;
#[cfg(feature = "plugin")]
pub mod usage_file;
#[cfg(feature = "plugin")]
mod workflow_sources;
#[cfg(feature = "plugin")]
mod yaml_field;

#[cfg(feature = "palette")]
pub mod palette;
#[cfg(feature = "protocol")]
pub mod protocol;
#[cfg(feature = "plugin")]
mod warning;
#[cfg(feature = "plugin")]
mod widgets;
#[cfg(feature = "plugin")]
mod workflow;

#[cfg(feature = "plugin")]
pub use futures::stream::BoxStream;
#[cfg(feature = "plugin")]
pub use tokio_util::sync::CancellationToken;
#[cfg(feature = "plugin")]
pub use warning::Warning;
#[cfg(feature = "plugin")]
pub use widgets::{WidgetChild, WidgetCosts, WidgetHost, WidgetRun, Widgets};

#[cfg(feature = "plugin")]
pub use github::{
    GitHubMethod, GitHubNeed, GitHubProblem, GitHubReader, GitHubRefusal, GitHubRepository,
    GitHubWriter,
};
pub use grouping::{brief, grouped, joined};

#[cfg(feature = "plugin")]
pub use admin::{
    ConfigApply, ConfigChange, ConfigEntry, ConfigOverridden, ConfigSetting, ConfigSettingKind,
    HookListing, PluginAdornmentListing, PluginApply, PluginContributionsListing, PluginListing,
    PluginPromptListing, PluginRuntimeView, PluginStatusListing, PluginToggle, SettingChange,
    SettingEdit, SettingEditReport, ThemeEntry, ThemeList,
};
#[cfg(feature = "plugin")]
pub use agent_sources::{AgentDraft, AgentSources, KnownAgent};
#[cfg(feature = "plugin")]
pub use agents::{
    AGENT_DEFINITION_PARENTS, AgentInfo, AgentLoad, AgentOutcome, AgentSent, ChildHandle,
    SKILL_PARENTS, read_only_mark,
};
#[cfg(feature = "plugin")]
pub use assignment::{Assigner, Assignment, HandBackError};
#[cfg(feature = "plugin")]
pub use attachment::{
    Attachment, AttachmentError, Input, Kind as AttachmentKind, MAX_BYTES as MAX_ATTACHMENT_BYTES,
};
#[cfg(feature = "protocol")]
pub use attention::{
    AttentionKind, Notifications, NotifyMethod, OwnerNeed, OwnerNews, OwnerNotice, OwnerNotices,
    Standing,
};
#[cfg(feature = "plugin")]
pub use auto_merge::{
    AutoMerge, AutoMergeOn, AutoMergePull, AutoMergeSettings, AutoMergeStarted, AutoMergeStatus,
    ContinueAutoMerge, MergePull, OpenOwnPull, ReadAutoMerge, SetAutoMerge, StartAutoMerge,
    StopAutoMerge, WhoMerges,
};
#[cfg(feature = "plugin")]
pub use automation::{
    CheckScript, Checked, ModelAnswer, RunCommit, RunGlance, RunHost, RunInput, RunItem,
    RunOutlook, RunRequest, RunState, RunStatus, RunWorkflow, Runner, SeenSession, StartRun,
    WorkflowOutlook, check_variable,
};
#[cfg(feature = "plugin")]
pub use background::{
    BackgroundEntry, BackgroundEntryState, BackgroundKill, BackgroundKind, BackgroundProcesses,
    BackgroundStart, BackgroundState, BackgroundStatus, BackgroundUnverified, BackgroundWake,
    BackgroundWakeEvent, BackgroundWakeListener, DEFAULT_BACKGROUND_LOG_CAP, WakeReason,
    WakeRequest, WakeTimer,
};
#[cfg(feature = "plugin")]
pub use base_env::BASE_ENV;
#[cfg(feature = "plugin")]
pub use browser::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSheets, BrowserSource,
    BrowserView, Sheet,
};
#[cfg(feature = "plugin")]
pub use browsing::{Attached as BrowserAttached, BrowserLink, BrowserSurface};
#[cfg(feature = "plugin")]
pub use changes::{
    ChangeCause, ChangeSet, ChangeSource, ChangeStatus, ChangeView, ChangedFile, DiffLine,
    FileDiff, Hunk, LineCounts, LineSide,
};
#[cfg(feature = "plugin")]
pub use closed_files::ClosedFiles;
#[cfg(feature = "plugin")]
pub use command::{
    Audience, CallTimeout, Command, CommandEffect, CommandIo, CommandPreview, CommandSpec,
    Invocation, PictureHost, QuestionHost, SubcommandSpec, TimeoutPaused,
};
#[cfg(feature = "plugin")]
pub use confined::{Finished, Keep, RunLimits};
#[cfg(feature = "plugin")]
pub use context::{
    CHANGED_NOTHING, ContextPolicy, EDIT_CONTEXT_POLICY_ID, EditContextPolicy,
    IDENTITY_CONTEXT_POLICY_ID, IdentityContextPolicy, SUMMARY_PREFIX, Summary, pinned_ids,
    removed_ids, summaries,
};
#[cfg(feature = "plugin")]
pub use context_sources::{ContextDraft, ContextSources, ContextStrategy, NoDraft, ProjectContext};
#[cfg(feature = "plugin")]
pub use diagram::{Diagram, DiagramBox, DiagramEnd, DiagramGroup, DiagramKind, DiagramLink};
#[cfg(feature = "plugin")]
pub use dictation::{Dictation, DictationEvent, RecordMode, Recording};
#[cfg(feature = "protocol")]
pub use error::{
    ApiError, Error, ErrorCode, ErrorEnvelope, FailedPlugin, PluginError, ProviderError, Result,
    SecretError, SessionError,
};
#[cfg(feature = "plugin")]
pub use events::{DiscardEvents, EventSink};
#[cfg(feature = "plugin")]
pub use executor::{
    ExecChild, Executor, ExecutorInfo, ExitStatus, Listener, ProcessSignal, Reaped, Signal,
    SpawnSpec, Stdin,
};
#[cfg(feature = "plugin")]
pub use frontend::{
    AsideSession, CommandActivity, CommandDoc, CommandLevel, Completion, CompletionKind,
    Completions, EditingMode, FormActivity, Frontend, FrontendHost, FrontendServices,
    FrontendStart, HelpEntry, HelpSection, HelpTopic, ImportFrom, KeyNames, Logo, Machine,
    NewSession, Page, PageContent, PageDetail, PagePart, PageRow, PromptAdornment,
    PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan, PromptLights, SlashCommand,
    SlashCommandEntry, SlashCommandOptions, SlashCommandSource, StoredSession, SubmitWhileRunning,
    SwitchTo, Switched, TakesHandoff, ThinkingVerbosity, TranscriptVerbosity,
};
#[cfg(feature = "plugin")]
pub use given::GivenServers;
#[cfg(feature = "plugin")]
pub use home::{home_dir, shown_path, tilde, tilde_said};
#[cfg(feature = "plugin")]
pub use hook_sources::{CommandHook, HookSources};
#[cfg(all(test, not(feature = "host")))]
pub use hooks::SessionState;
#[cfg(feature = "plugin")]
pub use hooks::{
    BashCall, BashOutput, ConfiguredHook, Confinement, ElicitationOutcome, ElicitationRequest,
    EndReason, FaultPolicy, HandlerCtx, HookOutcome, HookPayload, HookPhase, HookRunner,
    ModelRequestAnswer, ModelRequestHook, ModelRequestInput, ModelRequestPatch,
    ModelResponseAnswer, ModelResponseHook, ModelResponseInput, NoticeFn, RecordFn, RedactFn,
    RegisteredHook, SessionCtx, SessionEndAnswer, SessionEndHook, SessionEndInput,
    SessionStartAnswer, SessionStartHook, SessionStartInput, StorageFn, ToolAfterAnswer,
    ToolAfterHook, ToolAfterInput, ToolAfterPatch, ToolBeforeAnswer, ToolBeforeHook,
    ToolBeforeInput, ToolBeforePatch, TurnEndAnswer, TurnEndHook, TurnEndInput, TurnStartAnswer,
    TurnStartHook, TurnStartInput, UserMessageAnswer, UserMessageHook, UserMessageInput,
    UserMessagePatch, WarnFn, WorktreeSource,
};
#[cfg(feature = "plugin")]
pub use hosted::{HostedJob, HostedWork, JobNews, JobPost, JobSpent, JobStop};
#[cfg(feature = "plugin")]
pub use import::{
    IMPORT_TOOLS, ImportAdmin, ImportOffer, ImportReport, ImportRow, ImportState, ImportWhole,
};
#[cfg(feature = "plugin")]
pub use inputs::{FilledInputs, FormInput, InputForm, InputTakes};
#[cfg(feature = "plugin")]
pub use inspection::{
    InspectedAgent, InspectedStep, SentRequest, SentRequests, SentReview, StepKind,
};
#[cfg(feature = "plugin")]
pub use jobs::{JobInfo, JobList, JobLog, JobState, ReadJobLog, ReadJobs, SessionJobs, StopJob};
#[cfg(feature = "plugin")]
pub use library::{
    Deleted, Deletion, Ended, ExportFormat, ExportRequest, FoundKind, FoundLine, FoundSession,
    Kept, Preview, RunningSession, RunningState, SearchItem, SearchStream, SessionLibrary,
    SessionQuery, Skipped, Stays, StoredList, UsageNews, UsageQuery, UsageReport, UsageRow,
    UsageStream,
};
#[cfg(feature = "plugin")]
pub use lines::{
    LINE_OUTPUT_MAX, LineFile, LineOutcome, LineRan, LineTap, PluginLine, StartRequest,
};
#[cfg(feature = "plugin")]
pub use manager::{
    ConfigAdmin, ConfigDraft, CreateOpts, ForkChanges, ForkFiles, ForkOpts, ForkStart, Forked,
    ListFilter, Listing, OpenOptions, Opened, Placed, PluginAdmin, Presentation, Reconnected,
    ResumeOpts, ResumeTarget, SessionControl, SessionSurfaces, Sessions, StartupAnswer,
    StartupQuestion, StartupStep, StricterRule, Taken, ThemeAdmin, TurnHold, WorktreeAdmin,
    WorktreeChoice, WorktreeRemoved,
};
#[cfg(feature = "plugin")]
pub use manifest::{
    API_VERSION, ApiVersionError, Extra, MIN_API_VERSION, Manifest, NarrowCheck, NarrowRule,
    PluginPriority, negotiate_api_version,
};
#[cfg(feature = "plugin")]
pub use mcp_sources::{KnownServer, KnownTool, McpSources};
#[cfg(feature = "plugin")]
pub use memory_store::{
    KeptMemory, Memories, MemoryBy, MemoryChange, MemoryEdit, MemoryMade, MemoryNeed,
    MemoryProblem, MemoryStore, MemoryWhat, SessionMemory,
};
#[cfg(feature = "plugin")]
pub use mention::{MentionedFile, excerpt_block, mention_block, reference_block, split_mentions};
#[cfg(feature = "plugin")]
pub use name_source::{LineName, NameNote, NameSign, NameSource, NamedLine, Reference};
#[cfg(feature = "protocol")]
pub use names::ModelNames;
#[cfg(feature = "plugin")]
pub use offers::{
    ModelOffers, ModelPick, OfferedModel, OfferedPrice, OffersState, ProviderOffers, Unusable,
};
#[cfg(feature = "plugin")]
pub use opening_text::OpeningText;
#[cfg(feature = "plugin")]
pub use outside::OutsideSandbox;
#[cfg(feature = "plugin")]
pub use own_model::{OwnChoice, OwnModel, OwnReply, OwnRequest};
#[cfg(feature = "plugin")]
pub use page_actions::{
    FormField, FormItem, FormLevel, FormSwitch, OpenPage, PageAct, PageAction, PageAnswer,
    PageChoice, PageCode, PageField, PageFilled, PageForm, PageKey, PagePreview, PageQuestion,
};
#[cfg(feature = "palette")]
pub use palette::Palette;
#[cfg(feature = "plugin")]
pub use past::{
    PastCommand, PastPart, PastSession, PastSessions, PastTask, PastText, PastWhat, PastWords,
};
#[cfg(feature = "plugin")]
pub use paths::{
    AUTOMATIONS_CHECKS, AUTOMATIONS_DIR, BIN_DIR, BLOBS_DIR, BROWSER_DIR, CACHE_DIR, CHATS_DIR,
    CONFIG_FILE, CREDENTIALS_FILE, CURSOR_MCP_FILE, DEFAULT_READ_DENY, DELETED_DIR, DROPPED_FILE,
    EDITOR_SETTINGS_FILE, ENDED_FILE, EVENTS_FILE, GRANTS_FILE, HISTORY_DIR, HOME_PROTECTED,
    HOME_WRITE_PROTECTED, IMPORTS_FILE, JOBS_DIR, KEPT_FILE, KEYBINDS_FILE, LOCK_FILE, LOCK_SUFFIX,
    LOCKS_DIR, LOGS_DIR, META_FILE, NETWORK_DENIALS_FILE, OUTPUTS_DIR, PACKAGE_CACHE_DIR,
    PACKAGES_DATA_DIR, PACKAGES_DIR, PLUGIN_STATE_DIR, PROJECT_FILE, PROJECT_FILES,
    PROJECT_MCP_FILE, REAPED_FILE, RUN_DIR, SECRETS_FILE, SEEN_FILE, SERVO_HOME_DIR,
    SERVO_HOME_PROTECTED, SERVO_HOME_READABLE, SESSION_RUN_DIR, SESSION_STATE_DIRS,
    SESSION_STATE_FILES, SESSION_TMP_DIR, SESSION_USAGE_FILE, SESSIONS_DIR, SHARED_CONFIG_FILE,
    SSH_DIR, SSH_READABLE, STORAGE_FILE, THEMES_DIR, TRUST_FILE, TRUST_FILES_FILE, TURN_LOCK_FILE,
    UNSAVED_FILE, USAGE_DIR, WEB_DIR, WEB_PORTS_FILE, WIDGET_STATE_DIR, WIDGETS_DIR,
    WORKSPACES_FILE, WORKTREE_MARK, WORKTREES_DIR, attachment_read_denied, default_read_deny,
    follow_links, lock_beside, network_denials_path, resolve_links, resolve_read_deny,
};
#[cfg(feature = "plugin")]
pub use permissions::{
    ASKED_FOR, CHOSEN_BY_PERMISSIONS, CHOSEN_BY_SERVO, CommandGlob, FileAccess, FileRule,
    GlobCheck, LocalPortGrants, NAMES_IGNORE_CASE, PathGlob, PathMatcher, PathPlaces,
    PermissionAnswer, PermissionCheck, PermissionCheckPart, PermissionEntry, PermissionModeSource,
    PermissionReport, PolicyEntry, ProjectMode, ReviewedLine, ReviewerReport, SiteGrants, SiteRule,
    folded_name,
};
#[cfg(feature = "plugin")]
pub use plugin::{
    BuildInfo, CommandEntry, ConfigScope, Contributions, ExternalCommand, HostContext, OnUsed,
    Plugin, PluginConfig, PluginWarning, ProjectApproval, Registered, RegisteredChangeSource,
    RegisteredCommand, RegisteredContextPolicy, RegisteredDecisionProvider, RegisteredExecutor,
    RegisteredExternalCommand, RegisteredFrontend, RegisteredNameSource, RegisteredOpeningText,
    RegisteredPrompt, RegisteredPromptAdornment, RegisteredProvider, RegisteredReviewer,
    RegisteredSlashCommand, RegisteredSlashCommandSource, RegisteredStatus, RegisteredUndoCheck,
    Registering, Registry, SettingsLayer,
};
#[cfg(feature = "pricing")]
pub use pricing::{
    CacheRates, PriceCatalog, PriceTable, Pricing, PricingError, Rates, Tier, cost_of_reply,
};
#[cfg(all(feature = "process", unix))]
pub use process::ProcessExecutor;
#[cfg(feature = "plugin")]
pub use programs::{
    FoundProgram, FoundPrograms, ProgramDriver, ProgramLaunch, ProgramNews, ProgramPlace,
    ProgramQuestion, ProgramStep, ProgramWants,
};
#[cfg(feature = "plugin")]
pub use prompt::{InstructionSource, PromptBlock, PromptContribution, PromptEntry};
#[cfg(feature = "plugin")]
pub use protocol::connection::{BrowserAllowed, BrowserDone, RunBrowser};
#[cfg(feature = "protocol")]
pub use protocol::*;
#[cfg(feature = "plugin")]
pub use provider::{
    EndpointSecrets, ListedModel, ModelListFormat, Provider, ProviderEndpoint, ProviderFactory,
    redacted_url, secret_header_values,
};
#[cfg(feature = "plugin")]
pub use providers::{
    ConfiguredProvider, ProviderAdded, ProviderAdmin, ProviderChecked, ProviderChoice,
    ProviderChoices, ProviderRemoved, ProviderSetUp, ProviderSetup, ReviewerChoice,
    ReviewerChoices, SetupKey,
};
#[cfg(feature = "plugin")]
pub use review::{
    Answer, Decider, Decision, DecisionFactory, DecisionModel, DecisionRequest, EarlierCommand,
    FlagEntry, OwnerRefusal, Probabilities, Question, REVIEW_PURPOSE, Review, ReviewPlace,
    ReviewRequest, ReviewedScript, Reviewer, Said, Speaker, UndoCheck,
};
#[cfg(feature = "plugin")]
pub use rows::{
    ROW_ENV_PREFIX, Row, RowEntry, RowPart, RowScript, RowTemplate, RowTemplateError, RowValue,
    Rows, letters_apart,
};
#[cfg(feature = "plugin")]
pub use sandbox::{
    AuditSink, DEFAULT_ENV_ALLOW, DEFAULT_WEB_PORT, ExecutorContext, ExecutorFactory, GIT_STEERS,
    HostPort, MAX_LISTEN_PORTS, MIN_UNPRIVILEGED_PORT, NETWORK_DENIED, NOT_ON_ALLOWLIST,
    NetworkDenial, NetworkMode, NetworkPolicy, ReadScope, SandboxPosture, TextRedactor,
    canonical_ip, default_env_allow, env_allowed, steers_git, web_ports,
};
#[cfg(feature = "schema")]
pub use schema::settings_schema;
#[cfg(feature = "host")]
pub use secrets::SecretsSlot;
#[cfg(feature = "plugin")]
pub use secrets::{
    Redaction, RedactionStream, Redactor, SECRET_PREFIX, SecretEntry, SecretName, SecretOwner,
    SecretStore, SecretValue, SecretsHandle, StreamRedaction,
};
#[cfg(feature = "plugin")]
pub use service::{Service, ServiceHandle, ServiceSlot};
#[cfg(feature = "plugin")]
pub use session::{
    Activity, AgentBrief, AgentWorkspace, ApprovalReport, BTW_PURPOSE, COMPACTION_PURPOSE,
    ChildSpec, ConfigApplied, Delivery, EventStream, HANDOFF_PURPOSE, HistoryPage,
    InspectedMessage, Inspection, ModelInfo, Moment, OwnTurn, PromptReport, PromptSize,
    ReasoningInfo, ReloadReport, ReplyEnd, SessionDriver, SessionHandle, SessionOps, SessionRef,
    SharedWorktree, Spawned, StayOpen, StoredRecord, StreamItem, SummarizerReply,
    SummarizerRequest, TITLE_PURPOSE, TurnOutcome, ViewItem, ViewPages, ViewStream, Viewed,
    WatchFrom, Watched, WorkOrigin, WorktreeLeft, counts_as_request,
};
#[cfg(feature = "plugin")]
pub use skill_sources::{KnownSkill, SkillDraft, SkillSources};
#[cfg(feature = "plugin")]
pub use snippet::{Snippet, SnippetInk, SnippetReader, SnippetSpan};
#[cfg(feature = "plugin")]
pub use spend::{
    COST_UNITS_PER_USD, LimitReached, LimitSource, Spend, SpendCap, SpendKind, SpendLimit,
    Spending, format_count, format_usd,
};
#[cfg(feature = "plugin")]
pub use spending::{
    Estimated, SpendingCost, SpendingEntry, SpendingLimit, SpendingLimitKind, SpendingMessage,
    SpendingReport, SpendingSession, SpendingSource, SpendingTotals,
};
#[cfg(feature = "plugin")]
pub use status::StatusContribution;
#[cfg(feature = "plugin")]
pub use storage::{
    StorageAdmin, StoragePart, StorageReport, StorageRoom, StoredProblem, StoredSize, TrimReport,
    TrimRequest, TrimmedKind, TrimmedSession, parse_size, readable_size,
};
#[cfg(feature = "protocol")]
pub use telling::{
    Composing, agent_answers, ended_caption, hook_caption, is_skill_name, model_error_hint,
    readable_time, skill_turns, wake_caption,
};
#[cfg(feature = "plugin")]
pub use theme::{Code, Ground, Paint, Rgb, Role, Theme, Tone, hex, is_theme_name, parse_hex};
#[cfg(feature = "plugin")]
pub use tokens::{calibration, estimate_tokens, scaled};
#[cfg(all(unix, feature = "files"))]
pub use unlinked::{open_unlinked, read_unlinked};
#[cfg(feature = "plugin")]
pub use update::{AutoUpdates, UpdateAdmin, UpdateCheck};
#[cfg(feature = "plugin")]
pub use workflow::{StepAgent, WorkflowHost, WorkflowSupport};
#[cfg(feature = "plugin")]
pub use workflow_sources::{KnownWorkflow, WorkflowDraft, WorkflowSources};
#[cfg(feature = "plugin")]
pub use yaml_field::set_yaml_field;
