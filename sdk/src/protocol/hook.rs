//! Where in a session a plugin's hook, or a configured handler, can be asked to
//! act.
//!
//! The names are wire values: `plugin.error`, `hook.completed`, and configured
//! handler payloads all spell the point as one of these, so renaming a variant
//! breaks stored logs and configured handlers.

use serde::{Deserialize, Serialize};

use crate::protocol::Usage;

/// The points a session offers a plugin a hook at.
///
/// The order is the order a session reaches them in: session boundaries first
/// and last, turn and tool points inside a turn, and the operation points where
/// the operation happens. `SessionStart` and `SessionEnd` happen once per
/// session; every other point happens when its operation does, which can be once
/// per session, once per turn, or once per call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookPoint {
    /// Before the session's first turn.
    SessionStart,
    /// After the last one, however the session ended.
    SessionEnd,
    /// The turn's record is open and its user message is about to be committed.
    TurnStart,
    /// The input about to be committed as the turn's `user.message` or `outside.message`.
    UserMessage,
    /// The request about to be encoded and sent.
    ModelRequest,
    /// The reply that came back, before its tool calls run.
    ModelResponse,
    /// A `bash` call that is about to run.
    ToolBefore,
    /// The output of a `bash` call that ran.
    ToolAfter,
    /// A headless session is starting without a person to ask.
    Headless,
    /// Instructions were loaded for the model.
    InstructionsLoaded,
    /// The model has finished its answer and nothing waits to be read, so the turn is
    /// about to end.
    PreTurnEnd,
    /// A turn ended, however it ended.
    TurnEnd,
    /// A running turn was interrupted.
    Interrupt,
    /// A compaction is about to summarize the transcript.
    PreCompaction,
    /// A compaction committed.
    PostCompaction,
    /// An approval request is about to be offered.
    PermissionRequest,
    /// A worktree is about to be created.
    WorktreeCreate,
    /// A worktree is about to be removed.
    WorktreeRemove,
    /// A model switch is about to commit.
    PreModelSwitch,
    /// A model switch committed.
    PostModelSwitch,
    /// An MCP server asked for elicitation.
    McpElicitation,
    /// An MCP elicitation was resolved.
    McpElicitationResult,
}

impl HookPoint {
    /// The wire name, as the log spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "session_start",
            Self::SessionEnd => "session_end",
            Self::TurnStart => "turn_start",
            Self::UserMessage => "user_message",
            Self::ModelRequest => "model_request",
            Self::ModelResponse => "model_response",
            Self::ToolBefore => "tool_before",
            Self::ToolAfter => "tool_after",
            Self::Headless => "headless",
            Self::InstructionsLoaded => "instructions_loaded",
            Self::PreTurnEnd => "pre_turn_end",
            Self::TurnEnd => "turn_end",
            Self::Interrupt => "interrupt",
            Self::PreCompaction => "pre_compaction",
            Self::PostCompaction => "post_compaction",
            Self::PermissionRequest => "permission_request",
            Self::WorktreeCreate => "worktree_create",
            Self::WorktreeRemove => "worktree_remove",
            Self::PreModelSwitch => "pre_model_switch",
            Self::PostModelSwitch => "post_model_switch",
            Self::McpElicitation => "mcp_elicitation",
            Self::McpElicitationResult => "mcp_elicitation_result",
        }
    }

    /// Whether an answer here can end the turn.
    ///
    /// A turn has nothing to stop before it starts and nothing to stop once the reply is
    /// committed. What can be ended is the start of a turn, the input it carries, and the
    /// request it is about to send.
    #[must_use]
    pub fn can_stop(self) -> bool {
        matches!(
            self,
            Self::TurnStart | Self::UserMessage | Self::ModelRequest
        )
    }

    /// Whether a configured handler can block what happens here, without stopping the turn.
    #[must_use]
    pub fn can_block(self) -> bool {
        matches!(
            self,
            Self::PreCompaction
                | Self::PreTurnEnd
                | Self::PermissionRequest
                | Self::WorktreeCreate
                | Self::WorktreeRemove
                | Self::PreModelSwitch
                | Self::McpElicitation
                | Self::UserMessage
                | Self::ToolBefore
        )
    }

    /// Whether a configured handler can refuse what is asked for here.
    #[must_use]
    pub fn can_deny(self) -> bool {
        matches!(
            self,
            Self::ToolBefore | Self::PermissionRequest | Self::McpElicitation
        )
    }

    /// Whether a configured handler can allow what is asked for here.
    #[must_use]
    pub fn can_allow(self) -> bool {
        self == Self::PermissionRequest
    }

    /// Whether a configured handler can leave what is asked for here to the owner.
    #[must_use]
    pub fn can_ask(self) -> bool {
        matches!(self, Self::PermissionRequest | Self::McpElicitation)
    }

    /// Whether the model reads the text that a configured handler gives here.
    #[must_use]
    pub fn takes_context(self) -> bool {
        matches!(
            self,
            Self::SessionStart | Self::UserMessage | Self::ToolAfter
        )
    }
}

impl std::fmt::Display for HookPoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The name of a hook and its text in the content of a `hook.context`, without what Servo puts
/// around them.
///
/// `None` for any other content, such as what agents answered, which the transcript keeps
/// in the same role.
#[must_use]
pub fn hook_words(content: &str) -> Option<(&str, &str)> {
    let (name, rest) = match content.strip_prefix("The hook ") {
        Some(rest) => (rest.split_once(", ")?.0, rest),
        // What a plugin starts a conversation with.
        None => {
            let rest = content.strip_prefix("What is between the lines marked ")?;
            let (_, rest) = rest.split_once(" came from ")?;
            (rest.split_once(". ")?.0, rest)
        }
    };
    let (_, framed) = rest.split_once(" begins]\n")?;
    let (words, _) = framed.rsplit_once("\n[")?;
    Some((name, words))
}

/// Whether a `hook.context` with this `handler` has a text that a plugin gave the conversation
/// to begin with. A configured hook has a `#` and its number there.
///
/// People are not told of one: it is no work of the session, and the plugin has a place of
/// its own where it can be read.
#[must_use]
pub fn is_opening_text(handler: &str) -> bool {
    !handler.contains('#')
}

/// The provider and model a session is asking, as the config names them.
///
/// The pair is what a price table is keyed by, so a plugin that prices a request
/// looks the table up with exactly these two strings.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModelRef {
    /// The provider id, as `providers.<id>` in the config.
    pub provider: String,
    /// The model id the provider is asked for.
    pub model: String,
}

impl ModelRef {
    /// `model` of `provider`.
    #[must_use]
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
        }
    }
}

/// What a hook can read about the session it runs in.
///
/// One snapshot, published by the host, so a hook never reads a model from one
/// turn beside a context window from another.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SessionView {
    /// The provider and model the session asks now.
    pub model: Option<ModelRef>,
    /// The provider API in use, such as `anthropic-messages` or `openai-chat`.
    pub api: Option<String>,
    /// The context window of the current model, in tokens, when known.
    pub context_window: Option<u64>,
    /// The usage the most recent reply reported, when it reported any.
    pub last_usage: Option<Usage>,
    /// How many child sessions deep this session is; the root is zero.
    pub depth: u8,
}

impl SessionView {
    with_fields!(
        with_model => model: Option<ModelRef>,
        with_api => api: Option<String>,
        with_context_window => context_window: Option<u64>,
        with_last_usage => last_usage: Option<Usage>,
        with_depth => depth: u8,
    );
}

#[cfg(test)]
mod tests;
