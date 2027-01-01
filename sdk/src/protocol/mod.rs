//! Wire types for every boundary servo speaks across: the canonical transcript,
//! the session event log, the provider seam, the dispatcher JSON-RPC protocol
//! plugin commands arrive on, the [`connection`] a surface in another process
//! drives a session over, and the [`rpc`] an app speaks with `servo rpc`.
//!
//! The types are MIT like the crate that holds them, so a plugin author can
//! vendor them without inheriting the harness license (see
//! `spec/adr/0010-publishable-crates.md`). Schemas live in
//! `spec/tech/protocols.md`. The crate root re-exports this module, so a caller
//! names `servo_agent_sdk::Event` either way.
//!
//! Two rules keep `Provider::encode` byte-deterministic:
//!
//! - No `HashMap` in wire types. `serde_json::Map` keeps the order its keys were added
//!   in, and every map field here is one.
//! - Struct fields serialize in declaration order, so reordering a field is a
//!   wire change: stored `body_sha256` hashes stop verifying.

mod agent;
mod answer;
mod approval;
mod command;
#[cfg(feature = "plugin")]
pub mod connection;
mod context;
mod dispatch;
mod event;
mod grant;
mod harness_notes;
mod hook;
mod limits;
mod log;
mod memories;
mod message;
mod named;
mod network;
mod permission;
mod pick;
mod plan;
mod plugin_host;
mod program;
mod prompt;
mod question;
mod queue;
#[cfg(feature = "plugin")]
pub mod rpc;
mod run;
mod session;
mod snapshot;
mod text;
mod tool;
mod tool_pictures;
pub(crate) mod transcript;
#[cfg(feature = "plugin")]
pub mod view;
mod widget;
mod wire_name;
mod workflow;

pub use agent::{
    AgentDefinition, AgentState, AgentWorktree, ReportedAgent, RunOfWorkflow, SpendLimits,
};
pub use answer::{AnswerError, AnswerResult};
pub use approval::{
    ApprovalBy, ApprovalDecision, ApprovalId, ApprovalPolicy, ApprovalRecord, Capabilities, Denial,
    ESCALATION_KIND, Escalation, Grant, NetworkGrant,
};
pub use command::{
    AutoMergeFacts, CommandFacts, CommandNews, CriticFacts, GoalFacts, GoalState, WhoMerges,
    WorkflowFacts,
};
pub use context::{ContextEntry, ContextInfo, ContextPart, ContextUse, prompt_shares};
pub use dispatch::{
    InvokeParams, InvokeResult, METHOD_INVOKE, METHOD_OUTPUT, METHOD_SECRET_RESOLVED,
    METHOD_SESSION_RENAME, Notification, OUTPUT_CHUNK, OutputParams, REQUEST_LIMIT, Refusal,
    RenameParams, RenameResult, Request, Response, RpcError, STDIN_LIMIT, SecretResolvedParams,
    Stream, VERSION,
};
pub use event::{
    BlobRef, CallId, ChildKind, ChildSpawnSpec, CommittedPayload, ContextOp, EVENT_SCHEMA_VERSION,
    ErrorKind, Event, EventPayload, ExecOutcome, GoalNote, InvocationId, LogSchema, Logged,
    MIN_EVENT_SCHEMA_VERSION, ModelChangeReason, MsgId, NoticeKind, PlanNote, PluginRef,
    PromptLayout, PromptPart, PromptSection, ReapOutcome, ReqId, SessionEnd, SessionId, Sha256Hex,
    ShellRecord, Stamp, StopKind, StoppedBy, ToolCallDelta, TransientPayload, TurnId, TurnReason,
    WakeTrigger, log_schema,
};
pub use grant::{GrantDecision, GrantId, GrantRequest};
pub use hook::{HookPoint, ModelRef, SessionView, hook_words, is_opening_text};
pub use limits::SessionLimits;
#[cfg(feature = "plugin")]
pub(crate) use log::open_regular;
pub use log::{LogReadError, visit_committed};
pub use memories::{
    MemoryCounts, MemoryDid, MemoryTouch, is_memory_alone, memory_annotation, memory_sentence,
    memory_touches,
};
pub use message::{
    AssistantBlock, CacheTtl, ContentPart, Dialect, FinishReason, Media, Message, ModelDelta,
    ModelReply, ModelRequest, ProviderOpaque, ReasoningBlock, ReasoningDelta, ReasoningEcho,
    ReasoningEffort, ReasoningField, Routed, ServedBy, SystemRole, TextBlock, TextDelta, ToolCall,
    Usage, WireRequest, outside_words,
};
pub use named::{Excerpt, GithubState, LineRange, MentionKind, NamedFile};
pub use network::{
    DEFAULT_WEB_PORT, HostPort, NOT_ON_ALLOWLIST, NetworkMode, NetworkPolicy, canonical_ip,
};
pub use permission::{
    Allowance, AllowedBy, AskingAgent, AskingShell, COMMAND_PERMISSION_KIND, PERMISSIONS_ID,
    PermissionAccess, PermissionCause, PermissionDecision, PermissionEntry, PermissionId,
    PermissionItem, PermissionKind, PermissionMode, PermissionPattern, PermissionVerdict,
    ReviewAnswer, ReviewContext, ReviewResult,
};
pub use pick::PickItem;
pub use plan::{PlanAnswered, PlanFacts, PlanItem, PlanState, PlanTask, TaskChange, TaskState};
pub use plugin_host::{
    AskParams, AskResult, ContextResult, ContextTextParams, ContextTextResult, EditContextParams,
    EmptyResult, HookCallParams, METHOD_HOOK_CALL, METHOD_SESSION_CONTEXT,
    METHOD_SESSION_CONTEXT_TEXT, METHOD_SESSION_EDIT_CONTEXT, METHOD_SESSION_WARN, METHOD_UI_ASK,
    METHOD_UI_PICK, METHOD_UI_SUBMIT, METHOD_UI_WARN, PickParams, PickResult, SessionContextParams,
    SubmitParams, WarnParams,
};
pub use program::{AgentProgram, ProgramInfo, ProgramVersion};
pub use prompt::PromptEnv;
pub use question::{
    Asked, LateAnswer, MOST_STEPS, PREVIEW_BYTES, PREVIEW_LINES, QuestionId, QuestionLine,
    QuestionLook, QuestionOutcome, QuestionPage, QuestionRecord, QuestionReply, QuestionRequest,
    QuestionReview, QuestionSection, QuestionStep, ReviewChoice, ReviewField, ReviewMore,
    ReviewPart, ReviewReply, ReviewTab, ReviewWords, SecretAnswer, is_late_answer, preview_of,
};
pub use queue::{QueueId, QueuedFile, QueuedInput, UnsentInput, Withdrawal};
pub use run::{AutomationRun, OnAsk, OutsideText, RunTells, RunTerms};
pub use session::{
    CommandFilter, DEFAULT_MAX_DEPTH, ForkTake, ForkWorkspace, ForkedFiles, ForkedFrom, ModelRole,
    SessionMeta, SessionSource, SessionStatus,
};
pub use snapshot::{
    ContextEdit, ReapedRecord, SessionInfo, SessionSnapshot, TurnRecord, is_history,
};
pub use text::{display_safe, end_of, is_hidden, is_invisible, is_plain, without_escapes};
pub use tool::{
    BASH_TOOL_NAME, BashArgs, DEFAULT_TIMEOUT_S, DefaultTimeout, FunctionDefinition,
    OutputAnnotation, ToolDefinition, ToolKind, bash_tool_description, bash_tool_schema,
    resolve_dir,
};
pub use transcript::{
    Change, FOLDER_MOVED_NOTE, MESSAGE_IDS_HASH_SEED, Transcript, TranscriptEntry, hash_message_id,
    message_ids_hash, neutralised, result_header, safe_string, shell_message_text,
    tool_result_text,
};
pub use widget::{
    ShownWidget, WIDGET_PIECES_MOST, WIDGET_ROWS_MOST, WIDGET_TEXT_MOST, WidgetAnswer, WidgetColor,
    WidgetPage, WidgetPageRow, WidgetPiece, WidgetPlace, WidgetPress, WidgetRow, WidgetTab,
};
pub(crate) use wire_name::wire_name;
pub use workflow::{
    RunningWorkflow, WORKFLOW_STARTED, WorkflowAt, WorkflowGiven, WorkflowInk, WorkflowNews,
    WorkflowRepair, WorkflowStart, WorkflowState, time_taken, workflow_step, workflow_title,
};

/// Generates an opaque string id with a distinguishable type, so a tool call id
/// can never be passed where a message id belongs.
macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Clone,
            Debug,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            serde::Serialize,
            serde::Deserialize,
        )]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Wraps an id. Ids are opaque: servo never parses one.
            #[must_use]
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }
    };
}

pub(crate) use id_type;
