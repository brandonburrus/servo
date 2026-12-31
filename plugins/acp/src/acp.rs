//! The messages of the Agent Client Protocol, version 1, as far as Servo says or reads them.
//!
//! They are written by hand, so that a new version of the protocol is a choice and not an
//! update. The tests hold them to the official schema.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The version of the protocol.
pub(crate) const PROTOCOL: u16 = 1;

pub(crate) const AUTH_REQUIRED: i32 = -32000;
pub(crate) const NOT_FOUND: i32 = -32002;
pub(crate) const INTERNAL: i32 = -32603;

// ---- What the editor says ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Initialize {
    #[serde(default)]
    pub(crate) client_capabilities: Capabilities,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Capabilities {
    pub(crate) auth: AuthCapabilities,
    pub(crate) elicitation: Option<ElicitationCapabilities>,
    #[serde(rename = "_meta")]
    pub(crate) meta: Option<Map<String, Value>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct AuthCapabilities {
    pub(crate) terminal: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct ElicitationCapabilities {
    pub(crate) form: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NewSession {
    pub(crate) cwd: PathBuf,
    #[serde(default)]
    pub(crate) mcp_servers: Vec<McpServer>,
}

/// `session/load` and `session/resume`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredSession {
    pub(crate) session_id: String,
    pub(crate) cwd: PathBuf,
    #[serde(default)]
    pub(crate) mcp_servers: Vec<McpServer>,
}

#[derive(Deserialize)]
pub(crate) struct ListSessions {
    #[serde(default)]
    pub(crate) cwd: Option<PathBuf>,
    #[serde(default)]
    pub(crate) cursor: Option<String>,
}

/// `session/close` and `session/cancel`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AboutSession {
    pub(crate) session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetOption {
    pub(crate) session_id: String,
    pub(crate) config_id: String,
    pub(crate) value: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Prompt {
    pub(crate) session_id: String,
    pub(crate) prompt: Vec<Content>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CancelRequest {
    pub(crate) request_id: Value,
}

/// An MCP server that the editor knows. One without a `type` is a program.
#[derive(Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum McpServer {
    Remote {
        #[serde(rename = "type")]
        how: Remote,
        name: String,
        url: String,
        #[serde(default)]
        headers: Vec<Named>,
    },
    Program {
        name: String,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: Vec<Named>,
    },
    /// A way to reach one that Servo has not.
    Other {},
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Remote {
    Http,
    Sse,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Named {
    pub(crate) name: String,
    pub(crate) value: String,
}

/// A part of a message. Only text and links are said, and everything is read.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Content {
    Text {
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    Image {
        data: String,
        mime_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uri: Option<String>,
    },
    ResourceLink {
        name: String,
        uri: String,
    },
    Resource {
        resource: Resource,
    },
    #[serde(other)]
    Unknown,
}

impl Content {
    pub(crate) fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Resource {
    pub(crate) uri: String,
    /// Absent for one that is not text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) text: Option<String>,
}

/// The answer to a [`RequestPermission`].
#[derive(Deserialize)]
pub(crate) struct PermissionAnswer {
    pub(crate) outcome: PermissionOutcome,
}

#[derive(Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub(crate) enum PermissionOutcome {
    #[serde(rename_all = "camelCase")]
    Selected { option_id: String },
    #[serde(other)]
    Other,
}

/// The answer to an [`Elicit`].
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum FormAnswer {
    Accept {
        #[serde(default)]
        content: Option<Map<String, Value>>,
    },
    /// The owner said no, where any other end may only have closed the form.
    Decline,
    #[serde(other)]
    Other,
}

// ---- What Servo says ----

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Initialized {
    pub(crate) protocol_version: u16,
    pub(crate) agent_capabilities: Value,
    pub(crate) agent_info: AgentInfo,
    pub(crate) auth_methods: Vec<AuthMethod>,
}

#[derive(Serialize)]
pub(crate) struct AgentInfo {
    pub(crate) name: &'static str,
    pub(crate) title: &'static str,
    pub(crate) version: String,
}

/// A sign-in that the editor runs in a terminal, with these arguments after the ones it
/// starts the agent with.
#[derive(Serialize)]
pub(crate) struct AuthMethod {
    #[serde(rename = "type")]
    pub(crate) how: &'static str,
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) args: Vec<&'static str>,
}

/// The answer to each way to open a session.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionReady {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) session_id: Option<String>,
    pub(crate) config_options: Vec<ConfigOption>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionList {
    pub(crate) sessions: Vec<SessionInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next_cursor: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionInfo {
    pub(crate) session_id: String,
    pub(crate) cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    pub(crate) updated_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Prompted {
    pub(crate) stop_reason: StopReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StopReason {
    EndTurn,
    MaxTokens,
    Cancelled,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OptionsSet {
    pub(crate) config_options: Vec<ConfigOption>,
}

/// A menu of a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConfigOption {
    #[serde(rename = "type")]
    pub(crate) how: &'static str,
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) category: &'static str,
    pub(crate) current_value: String,
    pub(crate) options: Choices,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub(crate) enum Choices {
    Plain(Vec<Choice>),
    Grouped(Vec<ChoiceGroup>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ChoiceGroup {
    pub(crate) group: String,
    pub(crate) name: String,
    pub(crate) options: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Choice {
    pub(crate) value: String,
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
}

/// `session/update`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Update<'a> {
    pub(crate) session_id: &'a str,
    pub(crate) update: SessionUpdate,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "sessionUpdate", rename_all = "snake_case")]
pub(crate) enum SessionUpdate {
    UserMessageChunk(Chunk),
    AgentMessageChunk(Chunk),
    AgentThoughtChunk(Chunk),
    ToolCall(ToolCall),
    ToolCallUpdate(ToolCall),
    #[serde(rename_all = "camelCase")]
    AvailableCommandsUpdate {
        available_commands: Vec<Command>,
    },
    #[serde(rename_all = "camelCase")]
    ConfigOptionUpdate {
        config_options: Vec<ConfigOption>,
    },
    SessionInfoUpdate {
        title: String,
    },
    UsageUpdate {
        used: u64,
        size: u64,
    },
    /// The whole plan each time, which takes the place of the one before.
    Plan {
        entries: Vec<PlanEntry>,
    },
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct PlanEntry {
    pub(crate) content: String,
    pub(crate) priority: &'static str,
    pub(crate) status: EntryStatus,
    /// Whether Servo can go on with it, which the protocol does not say.
    #[serde(skip)]
    pub(crate) is_open: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EntryStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chunk {
    pub(crate) content: Content,
    pub(crate) message_id: String,
}

/// A new entry when it is told with a title, and else what is different about one.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToolCall {
    pub(crate) tool_call_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) status: Option<ToolStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) content: Option<Vec<ToolContent>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) locations: Option<Vec<Location>>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub(crate) meta: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ToolContent {
    Content {
        content: Content,
    },
    #[serde(rename_all = "camelCase")]
    Diff {
        path: PathBuf,
        /// Absent for a new file.
        #[serde(skip_serializing_if = "Option::is_none")]
        old_text: Option<String>,
        new_text: String,
    },
    /// A terminal that the editor only shows, by the `terminal_output` extension.
    #[serde(rename_all = "camelCase")]
    Terminal {
        terminal_id: String,
    },
}

impl ToolContent {
    pub(crate) fn text(text: impl Into<String>) -> Self {
        Self::Content {
            content: Content::text(text),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Location {
    pub(crate) path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) line: Option<u32>,
}

/// A slash command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Command {
    pub(crate) name: String,
    pub(crate) description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) input: Option<Hint>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Hint {
    pub(crate) hint: String,
}

/// `session/request_permission`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestPermission {
    pub(crate) session_id: String,
    pub(crate) tool_call: ToolCall,
    pub(crate) options: Vec<PermissionChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PermissionChoice {
    pub(crate) option_id: &'static str,
    pub(crate) name: String,
    pub(crate) kind: ChoiceKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ChoiceKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
}

/// `elicitation/create`, always a form.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Elicit {
    pub(crate) mode: &'static str,
    #[serde(flatten)]
    pub(crate) about: FormAbout,
    pub(crate) message: String,
    pub(crate) requested_schema: Value,
}

/// What a form belongs to. Before a session is open there is only the call that opens it.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum FormAbout {
    #[serde(rename_all = "camelCase")]
    Session { session_id: String },
    #[serde(rename_all = "camelCase")]
    Request { request_id: Value },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Withdraw {
    pub(crate) request_id: u64,
}
