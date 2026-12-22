use std::collections::BTreeMap;

use serde::de::Error as _;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::protocol::{
    ApprovalBy, ApprovalDecision, ApprovalId, ContentPart, Dialect, Escalation, FinishReason,
    ForkedFrom, HookPoint, QuestionId, QuestionOutcome, ReasoningEffort, ReasoningField, ServedBy,
    ToolCall, Usage, id_type,
};

id_type! {
    /// Identifies a session; also its directory name.
    SessionId
}
id_type! {
    /// Identifies a message in the transcript.
    MsgId
}
id_type! {
    /// Identifies a turn: one user message plus every model round it causes.
    TurnId
}
id_type! {
    /// Identifies one attempt to call the model. A retry gets a new `req_id`.
    ReqId
}
id_type! {
    /// Identifies a tool call, and names its saved output file.
    CallId
}
id_type! {
    /// Identifies one plugin command invocation. It is minted per invocation, so
    /// two calls of the same command stay apart in the log.
    InvocationId
}

/// Hex-encoded sha256. A stored hash must keep verifying, so this is only ever
/// derived from the bytes themselves.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Sha256Hex(String);

impl Sha256Hex {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Sha256Hex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Content address of a blob. The store writes each blob once, under its own
/// hash, so a reference resolves for as long as the session directory exists.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BlobRef(String);

impl BlobRef {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for BlobRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginRef {
    pub id: String,
    pub version: String,
}

/// Why a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnReason {
    Completed,
    Interrupted,
    Error,
    /// A plugin returned `Stop` from a hook.
    Stopped,
}

/// How a child session came to exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildKind {
    /// A plugin started it with a task of its own.
    Child,
    /// It was seeded from this transcript.
    Fork,
}

/// What a context edit does to the model's view of the transcript.
///
/// The log is never rewritten: an edit is its own record, and the view a policy
/// builds from the log changes while the stored messages stay as they were.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextOp {
    /// Leave the messages out of the view.
    Drop,
    /// Replace the messages in the view with one summary.
    Summarize,
    /// Protect the messages from a later `drop` or `summarize`.
    Pin,
    /// Withdraw a pin.
    Unpin,
}

impl ContextOp {
    /// The wire name, as the log spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Drop => "drop",
            Self::Summarize => "summarize",
            Self::Pin => "pin",
            Self::Unpin => "unpin",
        }
    }
}

/// What opening a session did with a process group a dead process left behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReapOutcome {
    /// The group was proven to be the one the record named, and was killed.
    Stopped,
    /// The recorded group could not be confirmed stopped, so it may still be
    /// running. Nothing was signalled, and the record is kept for a later
    /// attempt. This does not establish that a process is running.
    Unverified,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoppedBy {
    pub plugin: String,
    pub reason: String,
}

/// The class of a model-endpoint failure. The spec does not enumerate these, so
/// it is an open string: a new class must not break stored logs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ErrorKind(String);

impl ErrorKind {
    pub const CONNECT: &'static str = "connect";
    pub const TIMEOUT: &'static str = "timeout";
    pub const HTTP_STATUS: &'static str = "http_status";
    pub const STREAM: &'static str = "stream";
    pub const DECODE: &'static str = "decode";
    /// The account is out of quota or credit. Permanent: a retry spends the
    /// attempts and only delays the message that says what to do.
    pub const QUOTA: &'static str = "quota";
    /// The request was larger than the model's context window.
    pub const CONTEXT_LENGTH: &'static str = "context_length";
    /// A failure the provider could not classify. Never retried.
    pub const OTHER: &'static str = "other";

    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One line of `events.jsonl` and of the live broadcast.
///
/// `seq` is present exactly when the event was committed to the log, so a
/// transient delta carries neither `seq` nor `ts`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    /// RFC 3339 UTC with millisecond precision. The core stamps it, so this
    /// crate stays clock-free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts: Option<String>,
    #[serde(flatten)]
    pub payload: EventPayload,
}

impl Event {
    /// An event the log will keep. `seq` starts at 1 and is gap-free.
    #[must_use]
    pub fn committed(seq: u64, ts: impl Into<String>, payload: EventPayload) -> Self {
        Self {
            seq: Some(seq),
            ts: Some(ts.into()),
            payload,
        }
    }

    /// An event that is broadcast only. Streamed deltas will be folded into a
    /// later committed event, so persisting them would grow the log for nothing.
    #[must_use]
    pub fn transient(payload: EventPayload) -> Self {
        Self {
            seq: None,
            ts: None,
            payload,
        }
    }

    #[must_use]
    pub fn is_committed(&self) -> bool {
        self.seq.is_some()
    }
}

/// What caused the harness to activate an agent turn by itself.
///
/// A developer message carries the instruction the model receives; this names
/// the event for the transcript, which says why the harness spoke without
/// repeating the model-facing prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WakeTrigger {
    /// The requested background jobs settled.
    BackgroundJobs {
        /// How many jobs settled in this wake.
        count: usize,
    },
    /// A trigger kind this build does not know, kept so a newer build's log
    /// stays readable and rewrites without dropping its metadata.
    Unknown {
        /// The `kind` the newer build wrote.
        kind: String,
        /// Every other field the trigger carried, ordered deterministically.
        fields: BTreeMap<String, Value>,
    },
}

impl Serialize for WakeTrigger {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::BackgroundJobs { count } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "background_jobs")?;
                map.serialize_entry("count", count)?;
                map.end()
            }
            Self::Unknown { kind, fields } => {
                let mut map = serializer.serialize_map(Some(1 + fields.len()))?;
                map.serialize_entry("kind", kind)?;
                for (name, value) in fields {
                    if name != "kind" {
                        map.serialize_entry(name, value)?;
                    }
                }
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for WakeTrigger {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let mut map = Map::<String, Value>::deserialize(deserializer)?;
        let kind = map
            .remove("kind")
            .ok_or_else(|| D::Error::missing_field("kind"))?;
        let kind = kind
            .as_str()
            .ok_or_else(|| D::Error::custom("wake trigger `kind` must be a string"))?
            .to_owned();
        if kind == "background_jobs" {
            let count = map
                .remove("count")
                .ok_or_else(|| D::Error::missing_field("count"))?;
            let count = serde_json::from_value::<usize>(count).map_err(D::Error::custom)?;
            return Ok(Self::BackgroundJobs { count });
        }
        Ok(Self::Unknown {
            kind,
            fields: map.into_iter().collect(),
        })
    }
}

/// The event vocabulary this slice can emit. Names and fields come from
/// `spec/tech/protocols.md`; renaming one breaks stored logs.
///
/// Types the slice cannot produce yet (children, context edits) are
/// deliberately absent: the range of an enum should be the states the program can
/// reach.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum EventPayload {
    #[serde(rename = "session.created")]
    SessionCreated {
        schema_version: u32,
        session_id: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<SessionId>,
        /// How many spawns separate this session from one a person started.
        #[serde(default)]
        depth: u8,
        cwd: String,
        model: String,
        /// The configured endpoint name, not the encoder.
        provider: String,
        /// The encoder implementation serving `provider`.
        api: String,
        executor: String,
        servo_version: String,
        plugins: Vec<PluginRef>,
        system_prompt_sha256: Sha256Hex,
        system_prompt_blob: BlobRef,
        /// The effort the session started on, when its model supports effort
        /// control. Absent means the model's default or no control at all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_effort: Option<ReasoningEffort>,
        /// The session and turn this one was copied from, when it is a fork.
        /// Absent for a session started from nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        forked_from: Option<ForkedFrom>,
    },
    /// A stored session was opened again. It carries everything the rest of the
    /// log cannot be trusted for after a crash: what was recovered, and the
    /// prompt and model this run is using.
    #[serde(rename = "session.resumed")]
    SessionResumed {
        /// Committed events the log held when it was opened, including the ones
        /// recovery synthesized.
        recovered_events: u64,
        /// Bytes dropped from a torn tail, so a reader can say a line was lost.
        dropped_bytes: u64,
        servo_version: String,
        system_prompt_sha256: Sha256Hex,
        system_prompt_blob: BlobRef,
        /// Present only when this run's model differs from the one the log
        /// recorded, which is what `-m` on a resume does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        /// The effort this run resumed on, when it differs from what the log
        /// recorded because `--effort` named one. Absent leaves the recorded
        /// effort in place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_effort: Option<ReasoningEffort>,
    },
    /// The model this session asks changed mid-run.
    ///
    /// It is its own event rather than a second `session.resumed` because the
    /// switch is not a resume: nothing was recovered, and the turns before it
    /// still belong to the model that made them. A reader takes the latest one
    /// as what the session uses now, which is what a resume starts from.
    #[serde(rename = "model.changed")]
    ModelChanged {
        /// The configured endpoint name, not the encoder.
        provider: String,
        model: String,
        /// The encoder implementation serving `provider`. A switch may cross
        /// encoders, and the transcript is servo's own, so it re-encodes.
        api: String,
    },
    /// An explicit reload rebuilt the session's prompt and contributions.
    #[serde(rename = "session.reloaded")]
    SessionReloaded {
        /// The new rendered prompt's sha256.
        system_prompt_sha256: Sha256Hex,
        /// The new rendered prompt's blob.
        system_prompt_blob: BlobRef,
        /// The enabled plugins after the reload.
        plugins: Vec<PluginRef>,
        /// The encoder serving the session's provider from here on. A reload
        /// keeps the provider and model names, and the config behind them may
        /// have changed. Absent leaves the recorded one in place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api: Option<String>,
        /// The executor commands run under from here on, on the same terms.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        executor: Option<String>,
        /// The reload also withdrew the effort override, because the reloaded
        /// model does not declare it. Part of this record rather than a
        /// `reasoning.changed` after it, so a log never holds the reload
        /// without the withdrawal.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reasoning_effort_cleared: bool,
    },
    /// The effort the session asks its model for changed mid-run.
    #[serde(rename = "reasoning.changed")]
    ReasoningChanged {
        /// The effort the next request carries, or absent to return to the
        /// model's own default (or no effort control at all).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_effort: Option<ReasoningEffort>,
    },
    /// The session was named, by a person or by the model that summarized its
    /// first prompt.
    ///
    /// The latest name a person gave is the session's title; with none, the latest
    /// generated one; with none, the first message the title is otherwise taken
    /// from. A generated name therefore never replaces one a person gave, whichever
    /// landed first. It is a record of its own, not an edit of `meta.json`, because
    /// the cache is rebuilt from the log and a name that lived only in the cache
    /// would be lost with it. It is not conversation: a listing dates a session by
    /// the last record that is.
    #[serde(rename = "session.renamed")]
    SessionRenamed {
        /// The name as it is shown: trimmed, with no control characters, and cut
        /// to the length a title is shown at.
        title: String,
        /// The name came from the summarizer model, not from a person.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        generated: bool,
    },
    #[serde(rename = "user.message")]
    UserMessage {
        msg_id: MsgId,
        content: Vec<ContentPart>,
        /// Delivered into a turn that was already running, rather than opening
        /// one. Absent for the message that starts a turn, so a log written before
        /// steering existed reads as it always did.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        steered: bool,
    },
    /// A steered input was refused by a `user_message` hook before it was
    /// committed. The surface drops that input from its steering dock; what was
    /// queued behind it remains for the task that drives the session to queue.
    #[serde(rename = "steer.refused")]
    SteerRefused { turn_id: TurnId },
    /// Instruction text the harness delivered to the model on its own, such as
    /// a background job's wake-up. It is conversation, but not words a person
    /// typed: it runs no `UserMessage` hooks and names no session title.
    ///
    /// `trigger` names what activated the harness when it spoke on its own;
    /// absent for a developer message that was not a wake.
    #[serde(rename = "developer.message")]
    DeveloperMessage {
        msg_id: MsgId,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger: Option<WakeTrigger>,
    },
    #[serde(rename = "turn.started")]
    TurnStarted { turn_id: TurnId },
    #[serde(rename = "model.request")]
    ModelRequest {
        turn_id: TurnId,
        req_id: ReqId,
        attempt: u32,
        provider: String,
        api: String,
        encoder_version: u32,
        model: String,
        /// The effort the request asked for, when one was in force.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_effort: Option<ReasoningEffort>,
        /// Whether the encoder marked the request for the provider's prompt
        /// cache. Only the fact is recorded: the markers themselves are part of
        /// the wire bytes and never of the transcript. Absent means no markers.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        cache_markers: bool,
        /// The wire dialect the encoder wrote the request in, kept so a replay
        /// builds the same bytes without asking config or the catalog again.
        /// Absent means the default, which is how every earlier log reads.
        #[serde(default, skip_serializing_if = "Dialect::is_default")]
        dialect: Dialect,
        message_ids: Vec<MsgId>,
        /// The messages a `ModelRequest` hook left in the request, as the JSON
        /// array of the canonical `Message` list, when the hook changed them.
        ///
        /// `message_ids` names the transcript the request was built from; a hook
        /// that replaced that transcript leaves text only this blob holds, so the
        /// record cites it the way it cites a rewritten prompt. Absent means the
        /// transcript the ids cite is what was sent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        messages_blob: Option<BlobRef>,
        /// The tool list a hook left in the request, as the JSON array of the
        /// `ToolDefinition` list, when the hook changed it. Absent means the
        /// built-in `bash` schema.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools_blob: Option<BlobRef>,
        params: Map<String, Value>,
        system_prompt_sha256: Sha256Hex,
        body_sha256: Sha256Hex,
        body_len: u64,
    },
    /// Broadcast only: the streamed reasoning, text, and tool-call fragments.
    #[serde(rename = "model.delta")]
    ModelDelta {
        req_id: ReqId,
        /// What the model is thinking before it answers, when its provider
        /// streams it. Its own field rather than a flavour of `text`, so a
        /// reader tells a thought from an answer without reading either.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_call_delta: Option<ToolCallDelta>,
    },
    #[serde(rename = "model.retry")]
    ModelRetry {
        req_id: ReqId,
        attempt: u32,
        error_kind: ErrorKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<u16>,
        retry_in_ms: u64,
    },
    #[serde(rename = "model.response")]
    ModelResponse {
        req_id: ReqId,
        msg_id: MsgId,
        text: String,
        tool_calls: Vec<ToolCall>,
        /// The reasoning this reply carried, recorded so a resumed surface draws
        /// the thought the live one drew, and so the next request can carry it
        /// back to an endpoint that expects it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        /// The structured entries of this reply's reasoning, verbatim, for an
        /// endpoint that sends them. The next request echoes them back unchanged
        /// where its dialect asks for that, so they are recorded rather than
        /// rebuilt from `reasoning`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_details: Option<Vec<Value>>,
        /// The field `reasoning` arrived in, when not `reasoning_content`, so a
        /// resumed session echoes it the way the live one did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_field: Option<ReasoningField>,
        /// Who the endpoint says served this reply. Event-only: it is a fact
        /// about the wire reply, not part of what the transcript replays.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        served: Option<ServedBy>,
        /// How long the model spent reasoning, in milliseconds: the window
        /// between its first thought and the first thing it said after thinking.
        /// `None` when the reply carried no reasoning at all, or when it was read
        /// back from a log that predates the measurement.
        ///
        /// One field records one window. A turn that thinks, answers and thinks
        /// again spends more windows than this, and the ones after the first are
        /// only ever seen live: a resumed surface draws the first, which is the
        /// answer to how long this reply's reasoning took.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thought_ms: Option<u64>,
        finish_reason: FinishReason,
        usage: Usage,
        latency_ms: u64,
        /// Legacy wire key for the blob holding Servo's parsed reply.
        ///
        /// The blob is Servo's decoded reply shape, not provider wire bytes;
        /// the key stays `raw_blob` for compatibility with existing logs and
        /// readers.
        raw_blob: BlobRef,
        interrupted: bool,
    },
    #[serde(rename = "model.error")]
    ModelError {
        req_id: ReqId,
        error_kind: ErrorKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<u16>,
        message: String,
    },
    #[serde(rename = "tool.started")]
    ToolStarted {
        call_id: CallId,
        /// The model's one-line, human-readable label for the command. It is what
        /// a person reads instead of the command text.
        description: String,
        command: String,
        timeout_s: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shell: Option<String>,
    },
    /// Broadcast only: output as it arrives.
    #[serde(rename = "tool.output")]
    ToolOutput { call_id: CallId, data: String },
    #[serde(rename = "tool.finished")]
    ToolFinished {
        call_id: CallId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        /// POSIX signal number when the command was killed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signal: Option<i32>,
        timed_out: bool,
        interrupted: bool,
        shell_reset: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        duration_ms: u64,
        output_inline: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_path: Option<String>,
        output_bytes: u64,
        output_lines: u64,
        binary: bool,
    },
    /// A `bash` call a hook refused. It stands in for the `tool.finished` the
    /// call never earned, so the transcript pairs the call with a result and the
    /// model is told who refused it. There is no `tool.started`: the command was
    /// never run.
    #[serde(rename = "tool.vetoed")]
    ToolVetoed {
        call_id: CallId,
        /// The plugin that refused it, by id.
        plugin: String,
        /// Why, in the plugin's own words.
        reason: String,
    },
    /// A command a person asked the session to run, outside any turn. The model
    /// did not call it, so it has no `call_id` and no reply announcing it: the id
    /// is the session's own, minted as `shell_<n>` from the counter messages and
    /// turns share.
    #[serde(rename = "shell.started")]
    ShellStarted {
        shell_id: CallId,
        command: String,
        timeout_s: u64,
    },
    /// Broadcast only: that command's output as it arrives, already redacted.
    #[serde(rename = "shell.output")]
    ShellOutput { shell_id: CallId, data: String },
    /// How that command ended, and the message it became. It is the one record a
    /// fold reads: it folds to a user message the model reads before its next turn,
    /// addressed by `msg_id` the way a `user.message` is.
    #[serde(rename = "shell.finished")]
    ShellFinished {
        shell_id: CallId,
        /// The message this result folds to, so `context.edit` can drop or
        /// summarize it.
        msg_id: MsgId,
        /// The command as it was recorded, after redaction.
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        /// POSIX signal number when the command was killed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signal: Option<i32>,
        timed_out: bool,
        interrupted: bool,
        duration_ms: u64,
        output_inline: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_path: Option<String>,
        output_bytes: u64,
        output_lines: u64,
        binary: bool,
    },
    /// A plugin's hook raised, panicked, or ran past its timeout, so how it
    /// answered cannot be trusted. Its hooks are off for the rest of the session;
    /// the loop went on as if it had said `continue`.
    #[serde(rename = "plugin.error")]
    PluginError {
        plugin: String,
        point: HookPoint,
        message: String,
    },
    /// One configured hook handler finished its invocation.
    #[serde(rename = "hook.completed")]
    HookCompleted {
        event: HookPoint,
        handler: String,
        outcome: String,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// An MCP server asked the session to elicit input.
    #[serde(rename = "mcp.elicitation.requested")]
    McpElicitationRequested {
        server: String,
        request_id: String,
        mode: String,
        message: String,
    },
    /// An MCP elicitation was resolved.
    #[serde(rename = "mcp.elicitation.resolved")]
    McpElicitationResolved {
        server: String,
        request_id: String,
        mode: String,
        action: String,
        source: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// A plugin started a child session. Not a transcript event: the child has its
    /// own log, and the parent records only that it exists.
    #[serde(rename = "child.spawned")]
    ChildSpawned {
        child_id: SessionId,
        kind: ChildKind,
        /// The spec it was started with, as the plugin wrote it.
        spec: Value,
    },
    /// A change to the model's view of the transcript, applied by the context
    /// policy both live and when the log is read back.
    ///
    /// The ids name logged messages. A tool result has none: it is edited with
    /// the assistant message that made its call.
    #[serde(rename = "context.edit")]
    ContextEdit {
        op: ContextOp,
        msg_ids: Vec<MsgId>,
        /// The summary, for `summarize` and for nothing else.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    #[serde(rename = "turn.finished")]
    TurnFinished {
        turn_id: TurnId,
        reason: TurnReason,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopped_by: Option<StoppedBy>,
    },
    /// A process group a dead process left behind, and what this run did with
    /// it. The transcript's own account of that turn is a deliberate silence -
    /// the result says the turn was interrupted and claims nothing about the
    /// shell - so this is where the fact is kept.
    #[serde(rename = "command.reaped")]
    CommandReaped {
        /// The process group the record named.
        pid: u32,
        outcome: ReapOutcome,
        /// Why nothing was signalled. Present exactly when `unverified`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// The descendant session the group belonged to. Present only when the
        /// group was one a resumed session settled on behalf of a descendant;
        /// absent means the command was this session's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<SessionId>,
    },
    /// A plugin command a `servo` shim asked the session to run. It nests inside
    /// the `tool.started`/`tool.finished` pair of the bash call that ran it, and
    /// `call_id` is absent when no bash call hosted the invocation.
    #[serde(rename = "command.invoked")]
    CommandInvoked {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<CallId>,
        invocation_id: InvocationId,
        name: String,
        argv: Vec<String>,
    },
    /// How that invocation ended, and how long it took. One `command.invoked` has
    /// exactly one of these: an invocation that panicked is closed by the
    /// dispatcher's own recovery, not left open.
    #[serde(rename = "command.finished")]
    CommandFinished {
        invocation_id: InvocationId,
        exit_code: i32,
        duration_ms: u64,
    },
    /// Something needs a decision before the call can go on.
    #[serde(rename = "approval.requested")]
    ApprovalRequested {
        approval_id: ApprovalId,
        call_id: CallId,
        /// What is being asked, e.g. `sandbox.escalation`.
        kind: String,
        detail: Escalation,
    },
    /// The decision on one request.
    #[serde(rename = "approval.resolved")]
    ApprovalResolved {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        by: ApprovalBy,
    },
    /// The model asked the owner a question during a bash call.
    #[serde(rename = "question.requested")]
    QuestionRequested {
        question_id: QuestionId,
        call_id: CallId,
        question: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        choices: Vec<String>,
        #[serde(default)]
        multiple: bool,
        /// Whether a free-form answer may be empty or whitespace-only.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        allow_blank: bool,
    },
    /// The pending question was answered, declined, or cancelled.
    #[serde(rename = "question.resolved")]
    QuestionResolved {
        question_id: QuestionId,
        outcome: QuestionOutcome,
    },
    #[serde(rename = "warning")]
    Warning { code: String, message: String },
    /// A plugin-authored record, namespaced by the plugin that wrote it. The
    /// data is opaque to the core and must carry metadata only.
    #[serde(rename = "plugin.event")]
    PluginEvent {
        plugin: String,
        kind: String,
        data: Value,
    },
}

/// One fragment of a streamed tool call. Providers send the name and arguments
/// as deltas, so every field but the index is optional.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolCallDelta {
    pub index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<CallId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SystemRole;

    fn warning() -> EventPayload {
        EventPayload::Warning {
            code: "truncated".to_owned(),
            message: "reply hit the token limit".to_owned(),
        }
    }

    /// The log is one flat object per line: `seq` and `ts` sit beside the
    /// fields, not under a nested payload.
    #[test]
    fn committed_events_are_flat_lines() {
        let event = Event::committed(7, "2026-12-09T10:00:00.000Z", warning());
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "seq": 7,
                "ts": "2026-12-09T10:00:00.000Z",
                "type": "warning",
                "code": "truncated",
                "message": "reply hit the token limit"
            })
        );
        assert_eq!(serde_json::from_value::<Event>(json).unwrap(), event);
    }

    /// The spec names types with dots; `snake_case` would silently produce
    /// `user_message` and break every existing log.
    #[test]
    fn type_names_are_dotted() {
        let payload = EventPayload::UserMessage {
            msg_id: MsgId::from("msg_1"),
            content: vec![ContentPart::Text {
                text: "hello".to_owned(),
            }],
            steered: false,
        };
        let line = serde_json::to_string(&Event::committed(1, "2026-12-09T10:00:00.000Z", payload))
            .unwrap();
        assert_eq!(
            line,
            r#"{"seq":1,"ts":"2026-12-09T10:00:00.000Z","type":"user.message","msg_id":"msg_1","content":[{"type":"text","text":"hello"}]}"#
        );
    }

    /// A message that opened its turn writes exactly the line it always did, so
    /// a log from before steering reads back unchanged.
    #[test]
    fn a_user_message_that_opened_its_turn_is_not_steered() {
        let line = r#"{"type":"user.message","msg_id":"msg_1","content":[{"type":"text","text":"hello"}]}"#;
        let EventPayload::UserMessage { steered, .. } = serde_json::from_str(line).unwrap() else {
            panic!("a user message");
        };
        assert!(!steered, "an absent flag is a message that opened a turn");
    }

    #[test]
    fn a_developer_message_round_trips_as_its_own_event() {
        let payload = EventPayload::DeveloperMessage {
            msg_id: MsgId::from("msg_2"),
            content: "a job settled".to_owned(),
            trigger: None,
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "developer.message",
                "msg_id": "msg_2",
                "content": "a job settled"
            })
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
    }

    #[test]
    fn a_wake_trigger_round_trips_and_is_absent_when_none() {
        let payload = EventPayload::DeveloperMessage {
            msg_id: MsgId::from("msg_3"),
            content: "the job settled".to_owned(),
            trigger: Some(WakeTrigger::BackgroundJobs { count: 2 }),
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            json["trigger"],
            serde_json::json!({"kind": "background_jobs", "count": 2})
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
        let plain = EventPayload::DeveloperMessage {
            msg_id: MsgId::from("msg_4"),
            content: "not a wake".to_owned(),
            trigger: None,
        };
        let json = serde_json::to_value(&plain).unwrap();
        assert!(json.get("trigger").is_none());
    }

    #[test]
    fn a_background_jobs_wake_trigger_keeps_its_wire_shape() {
        let trigger = WakeTrigger::BackgroundJobs { count: 2 };
        assert_eq!(
            serde_json::to_string(&trigger).unwrap(),
            r#"{"kind":"background_jobs","count":2}"#
        );
        assert_eq!(
            serde_json::from_str::<WakeTrigger>(r#"{"kind":"background_jobs","count":2}"#).unwrap(),
            trigger
        );
        assert_eq!(
            serde_json::from_str::<WakeTrigger>(
                r#"{"kind":"background_jobs","count":2,"from_a_newer_build":true}"#
            )
            .unwrap(),
            trigger,
            "extra fields on a known trigger stay ignored as before"
        );
    }

    #[test]
    fn an_unknown_wake_trigger_keeps_its_kind_and_metadata() {
        let raw =
            r#"{"kind":"future_trigger","zeta":1,"alpha":{"nested":[true,"x"]},"label":"new"}"#;
        let trigger =
            serde_json::from_str::<WakeTrigger>(raw).expect("unknown trigger is readable");
        let WakeTrigger::Unknown {
            ref kind,
            ref fields,
        } = trigger
        else {
            panic!("an unknown kind does not become a known trigger");
        };
        assert_eq!(kind, "future_trigger");
        assert_eq!(fields.get("label"), Some(&Value::String("new".to_owned())));
        assert_eq!(fields.get("zeta"), Some(&Value::from(1)));
        assert_eq!(
            fields.get("alpha"),
            Some(&serde_json::json!({"nested": [true, "x"]}))
        );
        let rewritten = serde_json::to_string(&trigger).unwrap();
        assert_eq!(
            rewritten,
            r#"{"kind":"future_trigger","alpha":{"nested":[true,"x"]},"label":"new","zeta":1}"#
        );
        assert_eq!(
            serde_json::from_str::<WakeTrigger>(&rewritten).unwrap(),
            trigger
        );
        assert_eq!(
            serde_json::to_string(&trigger).unwrap(),
            rewritten,
            "rewriting an unknown trigger is deterministic"
        );

        let payload = EventPayload::DeveloperMessage {
            msg_id: MsgId::from("msg_5"),
            content: "a newer trigger spoke".to_owned(),
            trigger: Some(trigger),
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            json["trigger"],
            serde_json::json!({
                "kind": "future_trigger",
                "alpha": {"nested": [true, "x"]},
                "label": "new",
                "zeta": 1
            })
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
    }

    #[test]
    fn an_unknown_wake_trigger_may_carry_no_extra_fields() {
        let trigger = serde_json::from_str::<WakeTrigger>(r#"{"kind":"bare_future"}"#).unwrap();
        assert_eq!(
            trigger,
            WakeTrigger::Unknown {
                kind: "bare_future".to_owned(),
                fields: BTreeMap::new(),
            }
        );
        assert_eq!(
            serde_json::to_string(&trigger).unwrap(),
            r#"{"kind":"bare_future"}"#
        );
    }

    #[test]
    fn a_wake_trigger_without_a_valid_kind_or_count_is_refused() {
        for raw in [
            r#"{"count":2}"#,
            r#"{"kind":4}"#,
            r#"{"kind":null}"#,
            r#"{"kind":"background_jobs"}"#,
            r#"{"kind":"background_jobs","count":"two"}"#,
            r#"{"kind":"background_jobs","count":-1}"#,
        ] {
            assert!(
                serde_json::from_str::<WakeTrigger>(raw).is_err(),
                "{raw} is not a valid wake trigger"
            );
        }
    }

    /// The flag is written only when set, and survives a round trip.
    #[test]
    fn a_steered_user_message_says_so_and_round_trips() {
        let payload = EventPayload::UserMessage {
            msg_id: MsgId::from("msg_2"),
            content: vec![ContentPart::Text {
                text: "use the v2 api".to_owned(),
            }],
            steered: true,
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["steered"], true);
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
    }

    /// An edit is a flat `context.edit` line whose op is lower-case, and a `drop`
    /// carries no text: an absent field must not appear as `null`.
    #[test]
    fn a_context_edit_is_a_flat_dotted_line() {
        let drop = EventPayload::ContextEdit {
            op: ContextOp::Drop,
            msg_ids: vec![MsgId::from("msg_1"), MsgId::from("msg_3")],
            text: None,
        };
        let json = serde_json::to_value(&drop).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "context.edit", "op": "drop", "msg_ids": ["msg_1", "msg_3"]})
        );
        assert_eq!(serde_json::from_value::<EventPayload>(json).unwrap(), drop);

        let summarize = EventPayload::ContextEdit {
            op: ContextOp::Summarize,
            msg_ids: vec![MsgId::from("msg_1")],
            text: Some("the build was fixed".to_owned()),
        };
        let json = serde_json::to_value(&summarize).unwrap();
        assert_eq!(json["op"], "summarize");
        assert_eq!(json["text"], "the build was fixed");
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            summarize
        );
    }

    /// A reader must refuse an op it does not know rather than guess what the
    /// edit meant: the view is derived from these lines.
    #[test]
    fn an_unknown_context_op_is_not_read() {
        let line = serde_json::json!({"type": "context.edit", "op": "shuffle", "msg_ids": []});
        assert!(serde_json::from_value::<EventPayload>(line).is_err());
    }

    /// Transient events are broadcast only, so they carry no `seq`.
    #[test]
    fn transient_events_omit_seq_and_ts() {
        assert!(!Event::transient(warning()).is_committed());
        let json = serde_json::to_value(Event::transient(warning())).unwrap();
        assert!(json.get("seq").is_none());
        assert!(json.get("ts").is_none());
    }

    #[test]
    fn optional_fields_are_omitted() {
        let payload = EventPayload::ModelRetry {
            req_id: ReqId::from("req_1"),
            attempt: 1,
            error_kind: ErrorKind::new(ErrorKind::CONNECT),
            status: None,
            retry_in_ms: 1000,
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert!(json.get("status").is_none());
        assert_eq!(json["type"], "model.retry");
        assert_eq!(json["error_kind"], "connect");
    }

    /// Reasoning is its own field rather than more `text`: a surface that draws
    /// one and not the other has to be able to tell them apart.
    #[test]
    fn a_delta_of_thought_carries_no_text() {
        let payload = EventPayload::ModelDelta {
            req_id: ReqId::from("req_1"),
            reasoning: Some("weighing it".to_owned()),
            text: None,
            tool_call_delta: None,
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["reasoning"], "weighing it");
        assert!(json.get("text").is_none());
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
    }

    /// A reply that thought says so and says how long the wait was; one that did
    /// not carries neither field, so an endpoint that never reasons reads as it
    /// always did.
    #[test]
    fn a_reply_records_its_reasoning_and_the_wait_for_it() {
        let payload = EventPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_1"),
            reasoning: Some("counting".to_owned()),
            text: "done".to_owned(),
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 900,
            thought_ms: Some(6400),
            raw_blob: BlobRef::new("sha256:raw"),
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["reasoning"], "counting");
        assert_eq!(json["thought_ms"], 6400);
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );

        let quiet = EventPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_1"),
            reasoning: None,
            text: "done".to_owned(),
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 900,
            thought_ms: None,
            raw_blob: BlobRef::new("sha256:raw"),
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        };
        let json = serde_json::to_value(&quiet).unwrap();
        assert!(json.get("reasoning").is_none());
        assert!(json.get("thought_ms").is_none());
    }

    /// The two outcomes are not the same shape: a stopped group has nothing to
    /// explain, and an unverified one does.
    #[test]
    fn a_reaped_command_round_trips() {
        let stopped = EventPayload::CommandReaped {
            pid: 4711,
            outcome: ReapOutcome::Stopped,
            reason: None,
            session_id: None,
        };
        let json = serde_json::to_value(&stopped).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "command.reaped", "pid": 4711, "outcome": "stopped"})
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            stopped
        );

        let unverified = EventPayload::CommandReaped {
            pid: 4711,
            outcome: ReapOutcome::Unverified,
            reason: Some("the group started 3600s away from the record".to_owned()),
            session_id: None,
        };
        let json = serde_json::to_value(&unverified).unwrap();
        assert_eq!(json["type"], "command.reaped");
        assert_eq!(json["outcome"], "unverified");
        assert!(
            json["reason"].as_str().unwrap().contains("3600s"),
            "the reason is part of the record"
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            unverified
        );
    }

    /// A resumed session that settles a descendant's group records whose it was,
    /// and the id survives a write and a read of the log.
    #[test]
    fn a_reaped_descendants_command_names_its_session() {
        let json = serde_json::json!({
            "type": "command.reaped",
            "pid": 4711,
            "outcome": "stopped",
            "session_id": "ses_child"
        });
        let payload: EventPayload = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&payload).unwrap(),
            json,
            "the session the group belonged to is part of the record"
        );
    }

    /// Logs written before the field existed hold records without it. They must
    /// still read, and reading then writing one must not add a key, so a log
    /// rewritten by a newer reader is the log an older one wrote.
    #[test]
    fn a_reaped_record_without_a_session_reads_and_writes_back_unchanged() {
        for old in [
            r#"{"type":"command.reaped","pid":4711,"outcome":"stopped"}"#,
            r#"{"type":"command.reaped","pid":4711,"outcome":"unverified","reason":"gone"}"#,
        ] {
            let payload: EventPayload = serde_json::from_str(old).unwrap();
            assert_eq!(serde_json::to_string(&payload).unwrap(), old);
        }
        let explicit_null: EventPayload = serde_json::from_str(
            r#"{"type":"command.reaped","pid":4711,"outcome":"stopped","session_id":null}"#,
        )
        .unwrap();
        assert_eq!(
            serde_json::to_string(&explicit_null).unwrap(),
            r#"{"type":"command.reaped","pid":4711,"outcome":"stopped"}"#,
            "a null reads as absent and is not written back"
        );
    }

    /// An id is a string: a record that names the session some other way is
    /// refused rather than read as the session's own command.
    #[test]
    fn a_reaped_record_with_a_session_that_is_not_an_id_is_refused() {
        let wrong = r#"{"type":"command.reaped","pid":4711,"outcome":"stopped","session_id":7}"#;
        assert!(serde_json::from_str::<EventPayload>(wrong).is_err());
    }

    /// A resume before anything was recovered, and without a model override, is
    /// the common shape: the two optional fields must not appear as `null`.
    #[test]
    fn a_resume_event_round_trips() {
        let payload = EventPayload::SessionResumed {
            recovered_events: 12,
            dropped_bytes: 0,
            servo_version: "0.1.0".to_owned(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            model: None,
            provider: None,
            reasoning_effort: None,
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["type"], "session.resumed");
        assert!(json.get("model").is_none());
        assert!(json.get("provider").is_none());
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
    }

    #[test]
    fn reasoning_effort_events_round_trip_and_omit_when_unset() {
        let changed = EventPayload::ReasoningChanged {
            reasoning_effort: Some(ReasoningEffort::parse("high").unwrap()),
        };
        let json = serde_json::to_value(&changed).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "reasoning.changed", "reasoning_effort": "high"})
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            changed
        );
        let cleared = EventPayload::ReasoningChanged {
            reasoning_effort: None,
        };
        let json = serde_json::to_value(&cleared).unwrap();
        assert_eq!(json, serde_json::json!({"type": "reasoning.changed"}));
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            cleared
        );
    }

    #[test]
    fn resume_records_an_effort_override_and_model_request_records_effort() {
        let resume = EventPayload::SessionResumed {
            recovered_events: 0,
            dropped_bytes: 0,
            servo_version: "0.1.0".to_owned(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            model: None,
            provider: None,
            reasoning_effort: Some(ReasoningEffort::parse("low").unwrap()),
        };
        let json = serde_json::to_value(&resume).unwrap();
        assert_eq!(json["reasoning_effort"], "low");
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            resume
        );

        let request = EventPayload::ModelRequest {
            turn_id: TurnId::from("turn_1"),
            req_id: ReqId::from("req_1"),
            attempt: 1,
            provider: "local".to_owned(),
            api: "chat_completions".to_owned(),
            encoder_version: 4,
            model: "gpt-5".to_owned(),
            reasoning_effort: Some(ReasoningEffort::parse("high").unwrap()),
            message_ids: Vec::new(),
            messages_blob: None,
            tools_blob: None,
            params: Map::new(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            body_sha256: Sha256Hex::new("def"),
            body_len: 12,
            cache_markers: false,
            dialect: Default::default(),
        };
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json["reasoning_effort"], "high");
        // Off is absent, so a log written before the field existed reads back the
        // same and its recorded fingerprint still verifies.
        assert!(json.get("cache_markers").is_none(), "{json}");
        assert_eq!(
            serde_json::from_value::<EventPayload>(json.clone()).unwrap(),
            request
        );
        let mut marked = json;
        marked["cache_markers"] = true.into();
        let EventPayload::ModelRequest { cache_markers, .. } =
            serde_json::from_value::<EventPayload>(marked).unwrap()
        else {
            panic!("a request reads back as a request");
        };
        assert!(cache_markers);
    }

    /// `-m` on a resume has to be readable from the log, or a reader cannot tell
    /// which model produced the turns that follow.
    #[test]
    fn a_resume_event_keeps_the_model_override() {
        let payload = EventPayload::SessionResumed {
            recovered_events: 3,
            dropped_bytes: 17,
            servo_version: "0.1.0".to_owned(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            model: Some("gpt-5".to_owned()),
            provider: Some("local".to_owned()),
            reasoning_effort: None,
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["model"], "gpt-5");
        assert_eq!(json["dropped_bytes"], 17);
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
    }

    /// A switch names all three parts, because the model alone does not say which
    /// endpoint served it or which encoder wrote the bytes.
    #[test]
    fn a_model_change_round_trips() {
        let payload = EventPayload::ModelChanged {
            provider: "local".to_owned(),
            model: "gpt-5".to_owned(),
            api: "chat_completions".to_owned(),
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["type"], "model.changed");
        assert_eq!(json["model"], "gpt-5");
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
    }

    /// A refused steer names the turn it left; there is no message to fold.
    #[test]
    fn a_refused_steer_names_its_turn_and_round_trips() {
        let payload = EventPayload::SteerRefused {
            turn_id: TurnId::from("t1".to_owned()),
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "steer.refused", "turn_id": "t1"})
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
    }

    /// A rename is one flat line, and the only field is the name.
    #[test]
    fn a_rename_is_a_flat_dotted_line() {
        let payload = EventPayload::SessionRenamed {
            title: "fix the parser".to_owned(),
            generated: false,
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "session.renamed", "title": "fix the parser"})
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
        let missing = serde_json::json!({"type": "session.renamed"});
        assert!(serde_json::from_value::<EventPayload>(missing).is_err());

        let generated = EventPayload::SessionRenamed {
            title: "Fix the parser".to_owned(),
            generated: true,
        };
        let json = serde_json::to_value(&generated).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "session.renamed", "title": "Fix the parser", "generated": true})
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            generated
        );
    }

    #[test]
    fn ids_are_transparent_strings() {
        assert_eq!(
            serde_json::to_value(CallId::from("call_1")).unwrap(),
            serde_json::json!("call_1")
        );
        assert_eq!(CallId::from("call_1").as_str(), "call_1");
    }

    /// A command a person ran is three flat dotted lines: its start, its live
    /// output, and its end. The end is the `tool.finished` fields plus the message
    /// it became and the command itself, and an absent exit code or signal is
    /// omitted rather than written as `null`.
    #[test]
    fn a_persons_command_is_flat_dotted_lines_that_round_trip() {
        let started = EventPayload::ShellStarted {
            shell_id: CallId::from("shell_3"),
            command: "ls -la".to_owned(),
            timeout_s: 120,
        };
        let json = serde_json::to_value(&started).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "shell.started",
                "shell_id": "shell_3",
                "command": "ls -la",
                "timeout_s": 120,
            })
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            started
        );

        let output = EventPayload::ShellOutput {
            shell_id: CallId::from("shell_3"),
            data: "total 0\n".to_owned(),
        };
        let json = serde_json::to_value(&output).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "shell.output", "shell_id": "shell_3", "data": "total 0\n"})
        );
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            output
        );

        let finished = EventPayload::ShellFinished {
            shell_id: CallId::from("shell_3"),
            msg_id: MsgId::from("msg_4"),
            command: "ls -la".to_owned(),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 12,
            output_inline: "total 0\n".to_owned(),
            output_path: None,
            output_bytes: 8,
            output_lines: 1,
            binary: false,
        };
        let json = serde_json::to_value(&finished).unwrap();
        assert_eq!(json["type"], "shell.finished");
        assert_eq!(json["msg_id"], "msg_4");
        assert_eq!(json["command"], "ls -la");
        assert!(json.get("signal").is_none(), "an absent signal is omitted");
        assert!(json.get("output_path").is_none());
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            finished
        );
    }

    /// A result with every optional field set reads back whole, so a command a
    /// signal killed and a spilled output survive a resume.
    #[test]
    fn a_persons_command_that_was_killed_keeps_its_signal_and_spill() {
        let finished = EventPayload::ShellFinished {
            shell_id: CallId::from("shell_9"),
            msg_id: MsgId::from("msg_10"),
            command: "sleep 99".to_owned(),
            exit_code: None,
            signal: Some(15),
            timed_out: true,
            interrupted: false,
            duration_ms: 30_000,
            output_inline: "[output omitted]".to_owned(),
            output_path: Some("/s/outputs/bash-2.txt".to_owned()),
            output_bytes: 900_000,
            output_lines: 20_000,
            binary: false,
        };
        let json = serde_json::to_value(&finished).unwrap();
        assert_eq!(json["signal"], 15);
        assert_eq!(json["output_path"], "/s/outputs/bash-2.txt");
        assert!(json.get("exit_code").is_none());
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            finished
        );
    }

    /// The message a result became is how the model's view of it is edited, so a
    /// result with no `msg_id` is a corrupt line, not a message with a missing id.
    #[test]
    fn a_persons_command_result_without_its_message_id_is_not_read() {
        let line = serde_json::json!({
            "type": "shell.finished", "shell_id": "shell_1", "command": "true",
            "timed_out": false, "interrupted": false, "duration_ms": 1,
            "output_inline": "", "output_bytes": 0, "output_lines": 0, "binary": false,
        });
        assert!(serde_json::from_value::<EventPayload>(line).is_err());
    }

    /// A hosted invocation nests in the tool call's log: `call_id` when a bash
    /// call ran the shim, absent when no bash call hosted the invocation.
    #[test]
    fn a_command_invocation_records_where_it_came_from() {
        let hosted = EventPayload::CommandInvoked {
            call_id: Some(CallId::from("call_1")),
            invocation_id: InvocationId::from("inv_1"),
            name: "hello".to_owned(),
            argv: vec!["world".to_owned()],
        };
        assert_eq!(
            serde_json::to_value(&hosted).unwrap(),
            serde_json::json!({
                "type": "command.invoked",
                "call_id": "call_1",
                "invocation_id": "inv_1",
                "name": "hello",
                "argv": ["world"],
            })
        );
        let solo = EventPayload::CommandInvoked {
            call_id: None,
            invocation_id: InvocationId::from("inv_1"),
            name: "hello".to_owned(),
            argv: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&solo).unwrap()["call_id"],
            serde_json::Value::Null
        );

        let finished = EventPayload::CommandFinished {
            invocation_id: InvocationId::from("inv_1"),
            exit_code: 2,
            duration_ms: 7,
        };
        let json = serde_json::to_value(&finished).unwrap();
        assert_eq!(json["type"], "command.finished");
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            finished
        );
    }

    fn reply_with(served: Option<ServedBy>, reasoning_details: Option<Vec<Value>>) -> EventPayload {
        EventPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_1"),
            reasoning: None,
            reasoning_details,
            served,
            text: "done".to_owned(),
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage {
                reasoning_tokens: Some(0),
                ..Usage::default()
            },
            latency_ms: 900,
            thought_ms: None,
            raw_blob: BlobRef::new("sha256:raw"),
            interrupted: false,
            reasoning_field: None,
        }
    }

    /// Who served a reply and the structured thought are recorded only when the
    /// endpoint sent them, so every earlier log reads back as it always did.
    #[test]
    fn a_reply_records_who_served_it_and_its_reasoning_details() {
        let details = vec![serde_json::json!({"type": "reasoning.text", "text": "a"})];
        let payload = reply_with(
            Some(ServedBy {
                model: Some("gpt-5-2025-08-07".to_owned()),
                system_fingerprint: Some("fp_1".to_owned()),
                service_tier: None,
            }),
            Some(details.clone()),
        );
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["served"]["model"], "gpt-5-2025-08-07");
        assert_eq!(json["served"]["system_fingerprint"], "fp_1");
        assert!(json["served"].get("service_tier").is_none(), "{json}");
        assert_eq!(json["reasoning_details"], serde_json::json!(details));
        assert_eq!(json["usage"]["reasoning_tokens"], 0);
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            payload
        );
    }

    #[test]
    fn a_reply_without_either_field_serializes_without_them_and_reads_old_logs() {
        let json = serde_json::to_value(reply_with(None, None)).unwrap();
        assert!(json.get("served").is_none(), "{json}");
        assert!(json.get("reasoning_details").is_none(), "{json}");

        let mut legacy = json;
        legacy["usage"] = serde_json::json!({"input_tokens": 1, "output_tokens": 2});
        let EventPayload::ModelResponse {
            served,
            reasoning_details,
            usage,
            ..
        } = serde_json::from_value::<EventPayload>(legacy).unwrap()
        else {
            panic!("a reply reads back as a reply");
        };
        assert_eq!(served, None);
        assert_eq!(reasoning_details, None);
        assert_eq!(usage.reasoning_tokens, None);
    }

    #[test]
    fn a_request_records_a_dialect_only_when_it_is_not_the_default() {
        let request = |dialect| EventPayload::ModelRequest {
            turn_id: TurnId::from("turn_1"),
            req_id: ReqId::from("req_1"),
            attempt: 1,
            provider: "local".to_owned(),
            api: "chat_completions".to_owned(),
            encoder_version: 4,
            model: "gpt-5".to_owned(),
            reasoning_effort: None,
            cache_markers: false,
            dialect,
            message_ids: Vec::new(),
            messages_blob: None,
            tools_blob: None,
            params: Map::new(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            body_sha256: Sha256Hex::new("def"),
            body_len: 12,
        };
        let plain = serde_json::to_value(request(Dialect::default())).unwrap();
        assert!(plain.get("dialect").is_none(), "{plain}");
        let EventPayload::ModelRequest { dialect, .. } =
            serde_json::from_value::<EventPayload>(plain).unwrap()
        else {
            panic!("a request reads back as a request");
        };
        assert!(dialect.is_default());

        let developer = Dialect {
            system_role: SystemRole::Developer,
            ..Dialect::default()
        };
        let json = serde_json::to_value(request(developer)).unwrap();
        assert_eq!(json["dialect"]["system_role"], "developer");
        assert_eq!(
            serde_json::from_value::<EventPayload>(json).unwrap(),
            request(developer)
        );
    }

    #[test]
    fn quota_and_context_length_are_error_kinds_of_their_own() {
        assert_eq!(ErrorKind::new(ErrorKind::QUOTA).as_str(), "quota");
        assert_eq!(
            ErrorKind::new(ErrorKind::CONTEXT_LENGTH).as_str(),
            "context_length"
        );
        assert_eq!(
            serde_json::to_value(ErrorKind::new(ErrorKind::QUOTA)).unwrap(),
            serde_json::json!("quota")
        );
    }
}
