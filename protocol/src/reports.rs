//! What a session reports about itself: its prompt, its history, its turns, and what comes as it works.

use std::path::PathBuf;

use crate::{
    ApprovalPolicy, Event, PromptSection, QueuedInput, StoppedBy, TurnId, TurnReason, UnsentInput,
    Warning,
};

/// What one named part of the prompt, or of the tool schema, costs.
///
/// Built with [`PromptSize::new`]: the struct is `#[non_exhaustive]` so that a field
/// added later does not stop a frontend from compiling.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PromptSize {
    /// What the part is: a contribution id such as `core.base`, or a tool's name.
    pub id: String,
    /// Bytes of rendered text, or of the tool's JSON.
    pub bytes: usize,
    /// The estimated tokens for those bytes. An estimate, not a tokenizer's count.
    pub tokens: u64,
}

impl PromptSize {
    /// A part called `id` that takes `bytes`, estimated at `tokens`.
    #[must_use]
    pub fn new(id: impl Into<String>, bytes: usize, tokens: u64) -> Self {
        Self {
            id: id.into(),
            bytes,
            tokens,
        }
    }
}

/// A session's system prompt and what it costs, for [`SessionHandle::system_prompt`].
///
/// The struct is `#[non_exhaustive]` so that a field added later does not stop a
/// frontend from compiling; the session builds one from `Default` and fills it.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PromptReport {
    /// The exact text sent as the system message, after redaction.
    pub text: String,
    /// One entry per contribution in the order they render. `core.index` is the
    /// command index the model reads, and `core.base` is the part every session pays.
    /// A secret redacted from the prompt does not change what these measured.
    pub contributions: Vec<PromptSize>,
    /// Where each contribution's block stands in [`Self::text`], in the order they
    /// stand, without the blank lines that join them. Empty when a redaction
    /// straddled two blocks, which leaves no range to trust, and for an agent that
    /// sends its parent's prompt as it was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<PromptSection>,
    /// One entry per tool definition sent beside the prompt. Empty for a session
    /// that was started without tools.
    pub tools: Vec<PromptSize>,
    /// The definitions `tools` measures, as the model is sent them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub definitions: Vec<crate::ToolDefinition>,
    /// The estimated size of the whole prompt, tools not included.
    pub total_tokens: u64,
    /// The estimated size of the base contribution.
    pub base_tokens: u64,
    /// What the base contribution is held to.
    pub base_budget_tokens: u64,
    /// The `budgets.system_prompt_warn_limit` the prompt is measured against.
    pub system_prompt_warn_limit: u64,
    /// What a person is told when the prompt is over that limit, and `None` when it
    /// is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// How to resolve [`Self::warning`], and `None` when there is no warning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning_hint: Option<String>,
}

/// What an explicit session reload refreshed, as data.
///
/// The live slash commands, prompt adornments, and statuses a reload rebuilt are
/// objects, so they are read from the session's
/// [`SessionSurfaces`](crate::SessionSurfaces) instead.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReloadReport {
    /// The new rendered prompt hash.
    pub system_prompt_sha256: crate::Sha256Hex,
    /// The new rendered prompt blob reference.
    pub system_prompt_blob: crate::BlobRef,
    /// The enabled plugins after reload.
    pub plugins: Vec<crate::PluginRef>,
    /// The names of the rebuilt slash commands.
    pub slash_commands: Vec<String>,
    /// What a person should be told about the reloaded session, one line each:
    /// what startup would have warned about, and what the reload changed under
    /// them. A warning never stops a reload.
    pub warnings: Vec<Warning>,
    /// The `warnings` to show even where the rest are not: how commands are
    /// confined changed, a setting is ignored, or the reasoning effort was
    /// cleared.
    #[serde(default)]
    pub attention: Vec<Warning>,
}

impl ReloadReport {
    /// A reload that rendered this prompt and has nothing else to report yet.
    #[must_use]
    pub fn new(system_prompt_sha256: crate::Sha256Hex, system_prompt_blob: crate::BlobRef) -> Self {
        Self {
            system_prompt_sha256,
            system_prompt_blob,
            plugins: Vec::new(),
            slash_commands: Vec::new(),
            warnings: Vec::new(),
            attention: Vec::new(),
        }
    }

    /// Set the plugins enabled after the reload.
    #[must_use]
    pub fn with_plugins(mut self, plugins: Vec<crate::PluginRef>) -> Self {
        self.plugins = plugins;
        self
    }

    /// Set the names of the rebuilt slash commands.
    #[must_use]
    pub fn with_slash_commands(mut self, slash_commands: Vec<String>) -> Self {
        self.slash_commands = slash_commands;
        self
    }

    /// Set what a person should be told about the reloaded session.
    #[must_use]
    pub fn with_warnings(mut self, warnings: Vec<Warning>) -> Self {
        self.warnings = warnings;
        self
    }

    /// Set the warnings to show even where the rest are not. Each is also one of
    /// the [`warnings`](Self::warnings).
    #[must_use]
    pub fn with_attention(mut self, attention: Vec<Warning>) -> Self {
        self.attention = attention;
        self
    }
}

/// When a changed config applies, for [`SessionDriver::apply_config`].
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "when", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConfigApplied {
    /// It applies already.
    Now(ReloadReport),
    /// It applies when the work that is running ends.
    AfterTurn,
}

/// One item from a [`SessionHandle`]'s event stream.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum StreamItem {
    /// A committed or transient event, in the order the session wrote it.
    Event {
        /// The event itself. Boxed because an event is mostly payload: a stream
        /// carries hundreds of them and they are read one at a time.
        event: Box<Event>,
        /// When the session handed this to the stream, in microseconds since the
        /// Unix epoch, or `None` for one read back out of the log.
        ///
        /// A surface measures arrival to render from this, so an event that
        /// waited in a queue is timed with the wait in it. An event replayed from
        /// the log never waited anywhere, and a surface that timed one as if it
        /// had would report a number about the replay rather than the session.
        /// The wall clock can step backwards, so a reader treats a wait that
        /// comes out negative as zero.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        queued_at_unix_us: Option<u64>,
    },
    /// The reader fell behind and this many transient events were dropped.
    ///
    /// Only events that are not in the log can be dropped: a committed event a
    /// subscriber missed is replayed from the log rather than skipped, so a
    /// frontend that reconnects with [`subscribe`](SessionHandle::subscribe) and
    /// a `since` loses nothing it could have recorded.
    Lagged {
        /// How many events never reached the reader.
        dropped: u64,
    },
}

/// Some consecutive committed events, cut where no call is still open.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct HistoryPage {
    /// The events, oldest first.
    pub events: Vec<Event>,
    /// Whether the log holds events before these.
    pub more: bool,
}

impl HistoryPage {
    /// A page of `events`, with `more` before them or not.
    #[must_use]
    pub fn new(events: Vec<Event>, more: bool) -> Self {
        Self { events, more }
    }
}

/// A session at one moment, for a surface that joins it.
///
/// Apply `page`, then `waiting` where the page does not already hold them, then
/// `live`: they are ordinary events, so a surface folds them as it folds the stream.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Moment {
    /// The newest committed events, or those after the asked `seq`.
    pub page: HistoryPage,
    /// The reply and command output so far that no committed event holds yet, as
    /// broadcast events with their pieces joined. Output keeps only its end.
    pub live: Vec<Event>,
    /// The `approval.requested` and `question.requested` events with no answer yet.
    pub waiting: Vec<Event>,
    /// Messages sent and not yet read by the model, in the order they will be.
    pub queue: Vec<QueuedInput>,
    /// Messages left unsent when the session was last open, in the order they had.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsent: Vec<UnsentInput>,
    /// The `seq` of the last committed event, which is where to ask from again.
    pub position: u64,
    /// What there was to say of how the session started, for a client that did not see it start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
}

impl Moment {
    /// A moment holding `page` and nothing in progress, at `position`.
    #[must_use]
    pub fn new(page: HistoryPage, position: u64) -> Self {
        Self {
            page,
            position,
            ..Self::default()
        }
    }

    with_fields!(
        with_live => live: Vec<Event>,
        with_waiting => waiting: Vec<Event>,
        with_queue => queue: Vec<QueuedInput>,
        with_unsent => unsent: Vec<UnsentInput>,
        with_warnings => warnings: Vec<Warning>,
    );
}

/// How a turn ended, and what it said.
///
/// Build one with [`TurnOutcome::new`] and [`with_stopped_by`](TurnOutcome::with_stopped_by),
/// not as a struct literal: the struct is `#[non_exhaustive]` so that a field added
/// later, as `stopped_by` was, does not stop a frontend or a test double from
/// compiling.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TurnOutcome {
    /// The turn that just finished.
    pub turn_id: TurnId,
    /// Why it stopped.
    pub reason: TurnReason,
    /// The text of the last reply, which is empty for a turn that said nothing.
    pub text: String,
    /// The plugin that ended the turn, and what it said. Set only when `reason` is
    /// [`TurnReason::Stopped`]: every other ending has no plugin behind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<StoppedBy>,
}

impl TurnOutcome {
    /// A turn that ended for `reason` with `text` as its last reply, and no plugin
    /// behind it.
    #[must_use]
    pub fn new(turn_id: TurnId, reason: TurnReason, text: impl Into<String>) -> Self {
        Self {
            turn_id,
            reason,
            text: text.into(),
            stopped_by: None,
        }
    }

    /// Name the plugin that stopped the turn and the reason it gave.
    #[must_use]
    pub fn with_stopped_by(mut self, stopped_by: StoppedBy) -> Self {
        self.stopped_by = Some(stopped_by);
        self
    }
}

/// The reasoning effort a session is asking for and what its model supports.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReasoningInfo {
    /// The effort the next request carries, when one is in force.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The levels the model offers, as its source lists them.
    pub supported: Vec<String>,
    /// Who listed `supported`, in words such as `your config`. Absent when nothing
    /// lists levels for the model, so that any is sent; with a source, an empty
    /// `supported` is a model that has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl ReasoningInfo {
    with_fields!(
        with_effort => effort: Option<String>,
        with_supported => supported: Vec<String>,
        with_source => source: Option<String>,
    );
}

/// Who answers a session's approval requests.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ApprovalReport {
    /// Whether a person is asked. When not, `headless` answers.
    pub asks: bool,
    /// The policy for runs with nobody to ask, child sessions included.
    pub headless: ApprovalPolicy,
    /// Absolute folders a headless `always` may grant writes under. Empty
    /// means no write is auto-granted.
    pub roots: Vec<PathBuf>,
    /// Hosts a headless `always` may grant network access to. Empty means no
    /// host is auto-granted.
    pub hosts: Vec<String>,
}

impl ApprovalReport {
    /// A session that asks nothing and has approved nothing.
    #[must_use]
    pub fn new(headless: ApprovalPolicy) -> Self {
        Self {
            asks: false,
            headless,
            roots: Vec::new(),
            hosts: Vec::new(),
        }
    }

    with_fields!(
        with_asks => asks: bool,
        with_roots => roots: Vec<PathBuf>,
        with_hosts => hosts: Vec<String>,
    );
}

#[cfg(test)]
mod tests;
