use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::LazyLock;

use memchr::memmem::Finder;
use serde::de::Error as _;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::attention::AttentionKind;
use crate::{
    Allowance, AnswerResult, ApprovalBy, ApprovalDecision, ApprovalId, AskingAgent, AskingShell,
    AskingView, AssistantBlock, AutomationRun, CacheTtl, ContentPart, Dialect, Escalation,
    FinishReason, ForkWorkspace, ForkedFrom, GrantDecision, GrantId, GrantRequest, HookPoint,
    LateAnswer, ModelRef, OutputAnnotation, PermissionAccess, PermissionDecision, PermissionId,
    PermissionItem, PermissionKind, PermissionMode, ProviderOpaque, QuestionId, QuestionOutcome,
    QuestionPage, QuestionStep, QueueId, QueuedInput, ReasoningEffort, ReasoningField,
    ReviewAnswer, ReviewContext, ReviewResult, RunTerms, ServedBy, SessionLimits, SessionSource,
    ToolCall, UnsentInput, Usage, Withdrawal, display_safe, id_type,
};
use crate::{Excerpt, OutsideText};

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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PluginRef {
    pub id: String,
    pub version: String,
}

impl PluginRef {
    #[must_use]
    pub fn new(id: String, version: String) -> Self {
        Self { id, version }
    }
}

/// Why a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TurnReason {
    Completed,
    Interrupted,
    Error,
    /// A plugin returned `Stop` from a hook.
    Stopped,
}

/// How a session stands that another one waits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionEnd {
    /// It has nothing left to do.
    Finished,
    /// Somebody or something stopped its last turn, or its process ended.
    Stopped,
    /// Its last turn or its process ended with an error.
    Failed,
    /// It is not done. Also what this build does not know.
    #[default]
    #[serde(other)]
    Working,
}

/// How a child session came to exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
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
        crate::wire_name(&self)
    }
}

/// What opening a session did with a process group a dead process left behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReapOutcome {
    /// The group was proven to be the one the record named, and was killed.
    Stopped,
    /// The recorded group could not be confirmed stopped, so it may still be
    /// running. Nothing was signalled, and the record is kept for a later
    /// attempt. This does not establish that a process is running.
    Unverified,
}

/// What a stop was for, which is what a host decides by: `servo run` maps it to an
/// exit code. An open string like [`ErrorKind`], so a new kind does not break a
/// stored log or a host that has not heard of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct StopKind(String);

impl StopKind {
    /// A limit the owner set was reached, or could not be checked.
    pub const LIMIT: &'static str = "limit";
    /// A fail-closed hook faulted, so the host stopped the turn for it.
    pub const HOOK_FAULT: &'static str = "hook_fault";
    /// A command needed the owner's permission, and the run was told to end
    /// rather than go on without it.
    pub const PERMISSION: &'static str = "permission";

    #[must_use]
    pub fn new(kind: impl Into<String>) -> Self {
        Self(kind.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StoppedBy {
    pub plugin: String,
    pub reason: String,
    /// What the stop was for, when whoever made it said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<StopKind>,
    /// How a person can go on, in the plugin's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl StoppedBy {
    #[must_use]
    pub fn new(plugin: String, reason: String) -> Self {
        Self {
            plugin,
            reason,
            kind: None,
            hint: None,
        }
    }
}

/// Why a session asks another model than before.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelChangeReason {
    /// The owner chose it. The last such model is the session's main one, which a
    /// resume starts on.
    #[default]
    Owner,
    /// The model in use could not be reached.
    Backup,
}

impl ModelChangeReason {
    /// Whether the owner chose the model.
    #[must_use]
    pub fn is_owner(&self) -> bool {
        matches!(self, Self::Owner)
    }
}

/// The class of a model-endpoint failure. The spec does not enumerate these, so
/// it is an open string: a new class must not break stored logs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct ErrorKind(String);

impl ErrorKind {
    pub const CONNECT: &'static str = "connect";
    pub const TIMEOUT: &'static str = "timeout";
    /// An error status whose provider did not say what kind of failure it is.
    pub const HTTP_STATUS: &'static str = "http_status";
    /// The endpoint refused the prompt for exceeding the context window.
    pub const CONTEXT_LENGTH: &'static str = "context_length";
    pub const STREAM: &'static str = "stream";
    pub const DECODE: &'static str = "decode";
    /// The account is out of quota or credit. Permanent: a retry spends the
    /// attempts and only delays the message that says what to do.
    pub const QUOTA: &'static str = "quota";
    /// The endpoint is limiting how fast this account may ask. Waiting ends it.
    pub const RATE_LIMIT: &'static str = "rate_limit";
    /// The endpoint has no room for the request at the moment, for any account.
    pub const OVERLOADED: &'static str = "overloaded";
    /// The endpoint failed on its own side.
    pub const SERVER: &'static str = "server";
    /// The endpoint did not accept the API key.
    pub const INVALID_KEY: &'static str = "invalid_key";
    /// The provider has no model by that name, or not for this account.
    pub const NO_MODEL: &'static str = "no_model";
    /// The endpoint refused the request for a reason no other kind names.
    pub const INVALID_REQUEST: &'static str = "invalid_request";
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

    /// What is wrong with the provider that failed this way, to follow its name.
    #[must_use]
    pub fn outage(&self) -> &'static str {
        match self.as_str() {
            Self::RATE_LIMIT => "is limiting how fast it can be asked",
            Self::OVERLOADED => "is overloaded",
            Self::SERVER => "has a server error",
            Self::CONNECT => "cannot be reached",
            Self::TIMEOUT => "did not answer in time",
            Self::STREAM => "broke off its answer",
            _ => "failed",
        }
    }
}

/// What a [`EventPayload::Notice`] is about.
///
/// Only kinds a surface knows how to show are rendered; a surface ignores any
/// other kind, so a new notice never breaks an older reader.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoticeKind {
    /// The context was compacted, or the request to compact it had nothing to do.
    Compaction,
    /// A short status the harness tells the person, such as what a command did
    /// or why it did nothing.
    Feedback,
    /// What became of the goal that the owner set for the session.
    Goal(GoalNote),
    /// What became of the session's plan, or of one of its tasks.
    Plan(PlanNote),
    /// A kind this build does not know, preserved verbatim.
    #[doc(hidden)]
    Other(String),
}

/// What a notice about the session's goal says.
///
/// The message is the whole line, and starts with [`head`](Self::head), so a surface can
/// tell the two parts apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GoalNote {
    /// The owner set it.
    Set,
    /// It is worked on again, after it had stopped.
    GoesOn,
    /// The owner changed what it asks for, or its limits.
    Changed,
    /// The model said that it is met, and it is not.
    NotMet,
    /// It waits for the owner.
    NeedsInput,
    /// It is not worked on until the owner says so.
    Paused,
    Met,
    /// The owner gave it up.
    Ended,
    /// Another one took its place.
    Replaced,
}

impl GoalNote {
    /// Every one there is.
    pub const ALL: [Self; 9] = [
        Self::Set,
        Self::GoesOn,
        Self::Changed,
        Self::NotMet,
        Self::NeedsInput,
        Self::Paused,
        Self::Met,
        Self::Ended,
        Self::Replaced,
    ];

    const fn wire(self) -> &'static str {
        match self {
            Self::Set => "goal_set",
            Self::GoesOn => "goal_goes_on",
            Self::Changed => "goal_changed",
            Self::NotMet => "goal_not_met",
            Self::NeedsInput => "goal_needs_input",
            Self::Paused => "goal_paused",
            Self::Met => "goal_met",
            Self::Ended => "goal_ended",
            Self::Replaced => "goal_replaced",
        }
    }

    /// The words that the message starts with.
    #[must_use]
    pub const fn head(self) -> &'static str {
        match self {
            Self::Set => "Goal set",
            Self::GoesOn => "Goal goes on",
            Self::Changed => "Goal changed",
            Self::NotMet => "Goal not met",
            Self::NeedsInput => "Goal needs input",
            Self::Paused => "Goal paused",
            Self::Met => "Goal met",
            Self::Ended => "Goal ended",
            Self::Replaced => "Goal replaced",
        }
    }
}

/// What a notice about the session's plan says.
///
/// The message is the whole of it. Its first line can end in two spaces and words that matter
/// less, and the lines after it are the owner's notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PlanNote {
    /// Plan mode is on.
    Mode,
    /// Nothing keeps the model from changing the project in it.
    NotEnforced,
    /// Plan mode is off, with no plan.
    Off,
    /// The owner is to answer a plan.
    Proposed,
    Approved,
    /// The owner sent it back, or kept things as they were.
    Kept,
    TaskDone,
    TaskFailed,
    TaskWaits,
    TaskDropped,
    TaskAdded,
    /// It is to be done again.
    TaskOpen,
    Completed,
    /// One that this build does not know.
    #[serde(other)]
    Unknown,
}

impl PlanNote {
    /// Every one there is.
    pub const ALL: [Self; 13] = [
        Self::Mode,
        Self::NotEnforced,
        Self::Off,
        Self::Proposed,
        Self::Approved,
        Self::Kept,
        Self::TaskDone,
        Self::TaskFailed,
        Self::TaskWaits,
        Self::TaskDropped,
        Self::TaskAdded,
        Self::TaskOpen,
        Self::Completed,
    ];

    const fn wire(self) -> &'static str {
        match self {
            Self::Mode => "plan_mode",
            Self::NotEnforced => "plan_not_enforced",
            Self::Off => "plan_off",
            Self::Proposed => "plan_proposed",
            Self::Approved => "plan_approved",
            Self::Kept => "plan_kept",
            Self::TaskDone => "plan_task_done",
            Self::TaskFailed => "plan_task_failed",
            Self::TaskWaits => "plan_task_waits",
            Self::TaskDropped => "plan_task_dropped",
            Self::TaskAdded => "plan_task_added",
            Self::TaskOpen => "plan_task_open",
            Self::Completed => "plan_completed",
            Self::Unknown => "plan_unknown",
        }
    }

    /// The mark before its first line.
    #[must_use]
    pub const fn mark(self) -> char {
        match self {
            Self::TaskDone => '✓',
            Self::TaskFailed => '✗',
            Self::TaskWaits => '…',
            Self::TaskDropped => '–',
            Self::TaskAdded => '+',
            Self::TaskOpen => '○',
            _ => '◇',
        }
    }
}

impl NoticeKind {
    /// Decode the wire string, keeping an unknown one.
    #[must_use]
    pub fn new(raw: impl Into<String>) -> Self {
        let value = raw.into();
        match value.as_str() {
            "compaction" => Self::Compaction,
            "feedback" => Self::Feedback,
            _ => {
                let goal = GoalNote::ALL.into_iter().find(|note| note.wire() == value);
                let plan = PlanNote::ALL.into_iter().find(|note| note.wire() == value);
                match (goal, plan) {
                    (Some(note), _) => Self::Goal(note),
                    (None, Some(note)) => Self::Plan(note),
                    (None, None) => Self::Other(value),
                }
            }
        }
    }

    /// The wire string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Compaction => "compaction",
            Self::Feedback => "feedback",
            Self::Goal(note) => note.wire(),
            Self::Plan(note) => note.wire(),
            Self::Other(raw) => raw,
        }
    }
}

impl Serialize for NoticeKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for NoticeKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for NoticeKind {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("NoticeKind")
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
        })
    }
}

/// Where a committed event sits in its log, and when it was written.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Stamp {
    /// The committed sequence number.
    pub seq: u64,
    /// RFC 3339 UTC with millisecond precision, or empty when the log line
    /// carried no time.
    pub ts: String,
}

impl Stamp {
    fn time(&self) -> Option<&str> {
        (!self.ts.is_empty()).then_some(self.ts.as_str())
    }
}

/// The stamp as it sits on a line: two keys beside the payload's.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct StampFields<'a> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seq: Option<u64>,
    /// RFC 3339 UTC with millisecond precision. The core stamps it, so this
    /// crate stays clock-free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ts: Option<Cow<'a, str>>,
}

fn serialize_stamp<S: Serializer>(stamp: &Option<Stamp>, serializer: S) -> Result<S::Ok, S::Error> {
    StampFields {
        seq: stamp.as_ref().map(|stamp| stamp.seq),
        ts: stamp.as_ref().and_then(Stamp::time).map(Cow::Borrowed),
    }
    .serialize(serializer)
}

/// Reading the two keys as a struct, rather than flattening an `Option<Stamp>`,
/// keeps a malformed one an error instead of an absent stamp.
fn deserialize_stamp<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Stamp>, D::Error> {
    let fields = StampFields::deserialize(deserializer)?;
    Ok(fields.seq.map(|seq| Stamp {
        seq,
        ts: fields.ts.map(Cow::into_owned).unwrap_or_default(),
    }))
}

/// One line of `events.jsonl` and of the live broadcast.
///
/// `seq` is present exactly when the event was committed to the log, so a
/// transient delta carries neither `seq` nor `ts`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Event {
    #[serde(
        flatten,
        serialize_with = "serialize_stamp",
        deserialize_with = "deserialize_stamp"
    )]
    #[cfg_attr(feature = "schema", schemars(with = "StampFields<'static>"))]
    pub stamp: Option<Stamp>,
    #[serde(flatten)]
    pub payload: EventPayload,
}

impl Event {
    /// An event the log will keep. `seq` starts at 1 and is gap-free.
    #[must_use]
    pub fn committed(seq: u64, ts: impl Into<String>, payload: CommittedPayload) -> Self {
        Self {
            stamp: Some(Stamp { seq, ts: ts.into() }),
            payload: payload.into(),
        }
    }

    /// An event that is broadcast only. Streamed deltas will be folded into a
    /// later committed event, so persisting them would grow the log for nothing.
    #[must_use]
    pub fn transient(payload: TransientPayload) -> Self {
        Self {
            stamp: None,
            payload: EventPayload::Transient(payload),
        }
    }

    #[must_use]
    pub fn is_committed(&self) -> bool {
        self.stamp.is_some()
    }

    /// The committed sequence number, when the event has one.
    #[must_use]
    pub fn seq(&self) -> Option<u64> {
        self.stamp.as_ref().map(|stamp| stamp.seq)
    }

    /// The timestamp, when the event has one.
    #[must_use]
    pub fn ts(&self) -> Option<&str> {
        self.stamp.as_ref().and_then(Stamp::time)
    }
}

/// One record read from a session log.
///
/// A type this build does not know is kept whole as [`Logged::Unknown`] rather
/// than dropped or reported as corruption: readers skip it and a fork copies
/// its bytes, so an older build never destroys a newer build's data.
#[derive(Clone, Debug)]
#[cfg_attr(
    feature = "schema",
    derive(schemars::JsonSchema),
    schemars(with = "Event")
)]
#[allow(clippy::large_enum_variant)]
#[non_exhaustive]
pub enum Logged {
    /// A record whose type this build knows.
    Known(Event),
    /// A record whose type this build does not know.
    Unknown {
        /// The committed sequence number, when the line carries one.
        seq: Option<u64>,
        /// The timestamp, when the line carries one.
        ts: Option<String>,
        /// The event type tag the newer build wrote.
        r#type: String,
        /// The payload object exactly as written, without `seq` or `ts`.
        raw: Box<serde_json::value::RawValue>,
    },
}

impl PartialEq for Logged {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Known(left), Self::Known(right)) => left == right,
            (
                Self::Unknown {
                    seq: left_seq,
                    ts: left_ts,
                    r#type: left_type,
                    raw: left_raw,
                },
                Self::Unknown {
                    seq: right_seq,
                    ts: right_ts,
                    r#type: right_type,
                    raw: right_raw,
                },
            ) => {
                left_seq == right_seq
                    && left_ts == right_ts
                    && left_type == right_type
                    && left_raw.get() == right_raw.get()
            }
            _ => false,
        }
    }
}

impl Logged {
    /// Parse one complete log line, keeping an unknown record's payload intact.
    ///
    /// # Errors
    ///
    /// The line is not JSON, has no string `type`, or is a known record this
    /// build cannot decode.
    pub fn parse_line(line: &[u8]) -> Result<Self, serde_json::Error> {
        if let Some(event) = Self::of_this_schema(line) {
            return Ok(Self::Known(event));
        }
        let value: Value = serde_json::from_slice(line)?;
        let tag = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| serde::de::Error::missing_field("type"))?
            .to_owned();
        let normalized = if tag == "warning" {
            "session.warning"
        } else {
            tag.as_str()
        };
        if KNOWN_EVENT_TYPES.contains(&normalized) {
            return serde_json::from_value::<Event>(value).map(Logged::Known);
        }
        let seq = value.get("seq").and_then(Value::as_u64);
        let ts = value.get("ts").and_then(Value::as_str).map(str::to_owned);
        let mut payload = value;
        if let Some(object) = payload.as_object_mut() {
            object.remove("seq");
            object.remove("ts");
        }
        let raw = serde_json::value::to_raw_value(&payload)?;
        Ok(Self::Unknown {
            seq,
            ts,
            r#type: tag,
            raw,
        })
    }

    /// A committed event as this build writes it, which nearly every line of a log is. What
    /// an older one spelled differently, and what is broken, is left to the caller.
    fn of_this_schema(line: &[u8]) -> Option<Event> {
        #[derive(Deserialize)]
        struct Head<'a> {
            #[serde(borrow, rename = "type")]
            tag: Cow<'a, str>,
            seq: Option<u64>,
            #[serde(borrow)]
            ts: Option<Cow<'a, str>>,
            blocks: Option<serde::de::IgnoredAny>,
        }
        let line = std::str::from_utf8(line).ok()?;
        let head: Head<'_> = serde_json::from_str(line).ok()?;
        // The two whose older shapes `EventPayload` upgrades.
        if head.tag == "child.spawned" || (head.tag == "model.response" && head.blocks.is_none()) {
            return None;
        }
        Some(Event {
            stamp: head.seq.map(|seq| Stamp {
                seq,
                ts: head.ts.map(Cow::into_owned).unwrap_or_default(),
            }),
            payload: payload_of_line(&head.tag, line)?.into(),
        })
    }

    /// The committed sequence number, when the record has one.
    #[must_use]
    pub fn seq(&self) -> Option<u64> {
        match self {
            Self::Known(event) => event.seq(),
            Self::Unknown { seq, .. } => *seq,
        }
    }

    /// The timestamp, when the record has one.
    #[must_use]
    pub fn ts(&self) -> Option<&str> {
        match self {
            Self::Known(event) => event.ts(),
            Self::Unknown { ts, .. } => ts.as_deref(),
        }
    }

    /// The event type tag.
    #[must_use]
    pub fn event_type(&self) -> &str {
        match self {
            Self::Known(event) => event.payload.event_type(),
            Self::Unknown { r#type, .. } => r#type,
        }
    }

    /// Turn the record into the event vocabulary, preserving an unknown
    /// payload in [`EventPayload::Unknown`].
    #[must_use]
    pub fn into_event(self) -> Event {
        match self {
            Self::Known(event) => event,
            Self::Unknown {
                seq,
                ts,
                r#type,
                raw,
            } => Event {
                stamp: seq.map(|seq| Stamp {
                    seq,
                    ts: ts.unwrap_or_default(),
                }),
                payload: EventPayload::Unknown { r#type, raw },
            },
        }
    }
}

/// What a `session.created` record says about the log that holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LogSchema {
    /// The event schema version the writer used.
    pub version: u32,
    /// The Servo release that wrote the log, when the header names one.
    pub written_by: Option<String>,
}

/// What caused the harness to activate an agent turn by itself.
///
/// A developer message carries the instruction the model receives; this names
/// the event for the transcript, which says why the harness spoke without
/// repeating the model-facing prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "schema",
    derive(schemars::JsonSchema),
    schemars(with = "BTreeMap<String, Value>")
)]
#[non_exhaustive]
pub enum WakeTrigger {
    /// The requested background jobs settled.
    BackgroundJobs {
        /// How many jobs settled in this wake.
        count: usize,
    },
    /// Agents this session started ended.
    Agents {
        /// How many ended.
        count: usize,
    },
    /// Something happened in a run of a workflow that this session coordinates.
    Workflow {
        /// The name of the workflow.
        name: String,
    },
    /// The time a wake was given was up.
    WakeTime {
        /// How many jobs it waited for were still running.
        count: usize,
    },
    /// A job printed the text a wake waited for.
    JobOutput {
        /// The job's id.
        job: String,
    },
    /// The time that a wake waited for, and nothing else, was up.
    Timer {
        /// How long it waited.
        seconds: u64,
    },
    /// A plugin had the session do something for the owner.
    Plugin {
        /// The plugin's id.
        plugin: String,
        /// What it was about, such as `a failed check on #312: macOS`. It follows
        /// `continued after`, or `continued` when it starts with `because `.
        cause: String,
        /// What the owner asked for with the button or command that began it, in Servo's own
        /// words. Absent when they did nothing just then, such as for a failed check.
        asked: Option<String>,
    },
    /// Another session of the owner's that `wake` waited for is done, or the wait's time is up.
    Session {
        /// Its whole ID.
        id: SessionId,
        /// What it is called, for the owner. The model doesn't read it.
        title: Option<String>,
        /// How it stood then.
        how: SessionEnd,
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

impl WakeTrigger {
    /// What it came from, for a surface to draw: its `kind`, or the id of the plugin.
    #[must_use]
    pub fn source(&self) -> &str {
        match self {
            Self::BackgroundJobs { .. } => "background_jobs",
            Self::Agents { .. } => "agents",
            Self::Workflow { .. } => "workflow",
            Self::WakeTime { .. } => "wake_time",
            Self::JobOutput { .. } => "job_output",
            Self::Timer { .. } => "timer",
            Self::Plugin { plugin, .. } => plugin,
            Self::Session { .. } => "session",
            Self::Unknown { kind, .. } => kind,
        }
    }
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
            Self::Agents { count } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "agents")?;
                map.serialize_entry("count", count)?;
                map.end()
            }
            Self::Workflow { name } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "workflow")?;
                map.serialize_entry("name", name)?;
                map.end()
            }
            Self::WakeTime { count } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "wake_time")?;
                map.serialize_entry("count", count)?;
                map.end()
            }
            Self::JobOutput { job } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "job_output")?;
                map.serialize_entry("job", job)?;
                map.end()
            }
            Self::Timer { seconds } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "timer")?;
                map.serialize_entry("seconds", seconds)?;
                map.end()
            }
            Self::Plugin {
                plugin,
                cause,
                asked,
            } => {
                let mut map = serializer.serialize_map(None)?;
                map.serialize_entry("kind", "plugin")?;
                map.serialize_entry("plugin", plugin)?;
                map.serialize_entry("cause", cause)?;
                if let Some(asked) = asked {
                    map.serialize_entry("asked", asked)?;
                }
                map.end()
            }
            Self::Session { id, title, how } => {
                let mut map = serializer.serialize_map(None)?;
                map.serialize_entry("kind", "session")?;
                map.serialize_entry("id", id)?;
                if let Some(title) = title {
                    map.serialize_entry("title", title)?;
                }
                map.serialize_entry("how", how)?;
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
            .ok_or_else(|| D::Error::custom("wake trigger kind must be a string"))?
            .to_owned();
        if matches!(kind.as_str(), "background_jobs" | "agents" | "wake_time") {
            let count = map
                .remove("count")
                .ok_or_else(|| D::Error::missing_field("count"))?;
            let count = serde_json::from_value::<usize>(count).map_err(D::Error::custom)?;
            return Ok(match kind.as_str() {
                "agents" => Self::Agents { count },
                "wake_time" => Self::WakeTime { count },
                _ => Self::BackgroundJobs { count },
            });
        }
        if kind == "workflow" {
            let name = map
                .remove("name")
                .ok_or_else(|| D::Error::missing_field("name"))?;
            let name = serde_json::from_value::<String>(name).map_err(D::Error::custom)?;
            return Ok(Self::Workflow { name });
        }
        if kind == "job_output" {
            let job = map
                .remove("job")
                .ok_or_else(|| D::Error::missing_field("job"))?;
            let job = serde_json::from_value::<String>(job).map_err(D::Error::custom)?;
            return Ok(Self::JobOutput { job });
        }
        if kind == "timer" {
            let seconds = map
                .remove("seconds")
                .ok_or_else(|| D::Error::missing_field("seconds"))?;
            let seconds = serde_json::from_value::<u64>(seconds).map_err(D::Error::custom)?;
            return Ok(Self::Timer { seconds });
        }
        if kind == "plugin" {
            let mut text = |name: &'static str| {
                let value = map
                    .remove(name)
                    .ok_or_else(|| D::Error::missing_field(name))?;
                serde_json::from_value::<String>(value).map_err(D::Error::custom)
            };
            return Ok(Self::Plugin {
                plugin: text("plugin")?,
                cause: text("cause")?,
                asked: map
                    .remove("asked")
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(D::Error::custom)?,
            });
        }
        if kind == "session" {
            let mut field = |name: &'static str| map.remove(name);
            let id = field("id").ok_or_else(|| D::Error::missing_field("id"))?;
            let title = field("title").unwrap_or_default();
            let how = field("how").ok_or_else(|| D::Error::missing_field("how"))?;
            return Ok(Self::Session {
                id: serde_json::from_value(id).map_err(D::Error::custom)?,
                title: serde_json::from_value(title).map_err(D::Error::custom)?,
                how: serde_json::from_value(how).map_err(D::Error::custom)?,
            });
        }
        Ok(Self::Unknown {
            kind,
            fields: map.into_iter().collect(),
        })
    }
}

/// Read the schema header from one complete log line, when it is a record that names one: a
/// `session.created`, or a `session.resumed`, since whoever goes on with a session writes
/// records of its own schema behind the first. A log is of the highest schema that any of
/// them names.
///
/// What is added to a log without resuming its session, such as `session.moved`, names no
/// schema, so it must be of a type that an older reader may leave out.
///
/// Only the header is parsed, so a log from a newer version can be named before
/// any reader tries to decode fields it does not know. A malformed known record
/// is left to the typed parser, which reports it as corrupt at its line.
///
/// # Errors
///
/// The line is not JSON, or its header fields have the wrong JSON types.
pub fn log_schema(line: &[u8]) -> Result<Option<LogSchema>, serde_json::Error> {
    const NAMING: [&str; 2] = ["session.created", "session.resumed"];
    static MARKERS: LazyLock<[Finder<'static>; 2]> = LazyLock::new(|| NAMING.map(Finder::new));
    if MARKERS.iter().all(|marker| marker.find(line).is_none()) {
        return Ok(None);
    }
    let value: Value = serde_json::from_slice(line)?;
    let kind = value.get("type").and_then(Value::as_str);
    if !kind.is_some_and(|kind| NAMING.contains(&kind)) {
        return Ok(None);
    }
    let Some(version) = value
        .get("schema_version")
        .and_then(Value::as_u64)
        .and_then(|version| u32::try_from(version).ok())
    else {
        // A known record with a malformed header is left to the typed parser,
        // which reports it as corruption at its line.
        return Ok(None);
    };
    Ok(Some(LogSchema {
        version,
        written_by: value
            .get("servo_version")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }))
}

/// One thing a system prompt says, by the hash of how it says it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PromptPart {
    /// The contribution it is in, such as `skills.index`.
    pub block: String,
    /// What it is, such as `skill`. Absent for the block itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// What tells it from the others of its kind. For a block, how its text begins.
    pub name: String,
    /// The first 16 hex digits of the text's sha256, or `entries` for a block whose
    /// text is told apart by its entries. Absent when it is no longer there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

impl PromptPart {
    /// The [`kind`](Self::kind) of the part whose name is the folder the session works in.
    pub const FOLDER: &'static str = "working folder";

    /// The part `name` of `block`.
    #[must_use]
    pub fn new(
        block: impl Into<String>,
        kind: Option<String>,
        name: impl Into<String>,
        hash: Option<String>,
    ) -> Self {
        Self {
            block: block.into(),
            kind,
            name: name.into(),
            hash,
        }
    }
}

/// Where one contribution's block stands in a system prompt.
///
/// Built with [`PromptSection::new`]: the struct is `#[non_exhaustive]` so that a
/// field added later does not stop a frontend from compiling.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PromptSection {
    /// The contribution id, such as `core.base`. One that rendered two blocks is
    /// named by two sections.
    pub id: String,
    /// The byte of the text the block begins at.
    pub start: usize,
    /// The byte after the block's last.
    pub end: usize,
}

impl PromptSection {
    /// The block of `id` that stands from byte `start` up to byte `end`.
    #[must_use]
    pub fn new(id: impl Into<String>, start: usize, end: usize) -> Self {
        Self {
            id: id.into(),
            start,
            end,
        }
    }

    /// `text` cut before each of `sections`, each piece with the id of its section: one under
    /// the other they are the lines of `text` again. Sections that do not each begin a line of
    /// it, in order, name nothing.
    #[must_use]
    pub fn pieces<'a>(text: &'a str, sections: &'a [Self]) -> Vec<(Option<&'a str>, &'a str)> {
        let whole = vec![(None, text)];
        let mut pieces = Vec::with_capacity(sections.len() + 1);
        let (mut from, mut id) = (0, None);
        for section in sections {
            if section.start > from || id.is_some() {
                let before = text.get(from..section.start);
                let Some(before) = before.and_then(|piece| piece.strip_suffix('\n')) else {
                    return whole;
                };
                pieces.push((id, before));
            }
            (from, id) = (section.start, Some(section.id.as_str()));
        }
        let Some(rest) = text.get(from..) else {
            return whole;
        };
        pieces.push((id, rest));
        pieces
    }
}

/// What a system prompt was put together from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PromptLayout {
    /// The directory the prompt names as the one to work in.
    pub cwd: String,
    /// Where each contribution's block stands in the text.
    pub sections: Vec<PromptSection>,
    /// What the model can be told a change of.
    pub parts: Vec<PromptPart>,
}

impl PromptLayout {
    /// A prompt for `cwd`, made of `parts`, whose blocks stand at `sections`.
    #[must_use]
    pub fn new(
        cwd: impl Into<String>,
        sections: Vec<PromptSection>,
        parts: Vec<PromptPart>,
    ) -> Self {
        Self {
            cwd: cwd.into(),
            sections,
            parts,
        }
    }
}

/// A picture that the model showed the user, kept as the file it was made from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct UserPicture {
    pub media_type: String,
    /// Where the bytes of the file are kept.
    pub blob: BlobRef,
    /// What the file is called.
    pub name: String,
    /// What the model says that it shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Its width in pixels, the right way up.
    pub width: u32,
    pub height: u32,
}

impl UserPicture {
    #[must_use]
    pub fn new(
        media_type: impl Into<String>,
        blob: BlobRef,
        name: impl Into<String>,
        (width, height): (u32, u32),
    ) -> Self {
        Self {
            media_type: media_type.into(),
            blob,
            name: name.into(),
            caption: None,
            width,
            height,
        }
    }

    #[must_use]
    pub fn with_caption(mut self, caption: Option<String>) -> Self {
        self.caption = caption;
        self
    }
}

/// The event-log schema version this build writes and reads.
///
/// A `session.created` carrying a higher version is a log this build cannot
/// read: readers report it instead of guessing at fields they do not know.
/// Older versions stay readable, through a migration where one is needed.
pub const EVENT_SCHEMA_VERSION: u32 = 19;

/// The oldest event schema version this build still reads.
pub const MIN_EVENT_SCHEMA_VERSION: u32 = 1;

fn schema_version() -> u32 {
    EVENT_SCHEMA_VERSION
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

fn message_ids_hash_seed() -> u64 {
    crate::MESSAGE_IDS_HASH_SEED
}

/// Declares the event vocabulary once and derives the known-payload codec beside
/// it. `EventPayload` keeps an `Unknown` arm so a record a newer build wrote
/// survives a read and a fork; the private enum is what serde decodes known
/// tags into, keeping unknown fields on known records additively tolerated.
macro_rules! event_payload {
    (
        $(
            $(#[$variant_doc:meta])*
            $variant:ident($tag:literal) {
                $(
                    $(#[$field_doc:meta])*
                    $(@serde($($serde:tt)*))?
                    $field:ident : $ty:ty,
                )*
            },
        )* $(,)?
    ) => {
        /// The event vocabulary this slice can commit. Names and fields come from
        /// `spec/tech/protocols.md`; renaming one breaks stored logs.
        ///
        /// Types the slice cannot produce yet (children, context edits) are
        /// deliberately absent: the range of an enum should be the states the program can
        /// reach.
        #[derive(Clone, Debug)]
        #[non_exhaustive]
        pub enum EventPayload {
            $(
                $(#[$variant_doc])*
                $variant {
                    $(
                        $(#[$field_doc])*
                        $field: $ty,
                    )*
                },
            )*
            /// A broadcast-only payload. It carries no sequence number and is
            /// never written to the log; the variant exists so one wire type can
            /// decode either kind.
            Transient(TransientPayload),
            /// A record whose `type` this build does not know. The raw payload is
            /// kept intact so reading and forking preserve it for a build that
            /// does know the type.
            Unknown {
                r#type: String,
                raw: Box<serde_json::value::RawValue>,
            },
        }

        /// The committed half of the event vocabulary. [`Event::committed`] and
        /// the emitter accept only this enum, so a transient payload cannot be
        /// persisted by mistake; [`EventPayload`] is the flat wire union that
        /// also decodes transient records and ones this build does not know.
        #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(tag = "type")]
        #[non_exhaustive]
        pub enum CommittedPayload {
            $(
                #[serde(rename = $tag)]
                $variant {
                    $(
                        $(#[$field_doc])*
                        $(#[serde($($serde)*)])?
                        $field: $ty,
                    )*
                },
            )*
        }

        impl From<CommittedPayload> for EventPayload {
            fn from(value: CommittedPayload) -> Self {
                match value {
                    $(
                        CommittedPayload::$variant { $($field),* } => {
                            Self::$variant { $($field),* }
                        }
                    )*
                }
            }
        }

        impl CommittedPayload {
            /// The event type tag as it is written to the log.
            #[must_use]
            pub fn event_type(&self) -> &'static str {
                match self {
                    $(
                        Self::$variant { .. } => $tag,
                    )*
                }
            }

            /// The committed form of a wire payload, when it has one.
            fn known(value: &EventPayload) -> Option<Self> {
                match value {
                    $(
                        EventPayload::$variant { $($field),* } => {
                            Some(Self::$variant { $($field: $field.clone()),* })
                        }
                    )*
                    EventPayload::Transient(_) | EventPayload::Unknown { .. } => None,
                }
            }
        }

        const KNOWN_EVENT_TYPES: &[&str] = &[$($tag),*];

        /// The payload of a known `tag` read straight from its line, or `None` when it does
        /// not read that way. [`CommittedPayload`] reads the same from a [`Value`], at many
        /// times the cost, since every string of the line is copied on the way.
        fn payload_of_line(tag: &str, line: &str) -> Option<CommittedPayload> {
            match tag {
                $(
                    $tag => {
                        #[derive(serde::Deserialize)]
                        struct Fields {
                            $(
                                $(#[serde($($serde)*)])?
                                $field: $ty,
                            )*
                        }
                        let Fields { $($field),* } = serde_json::from_str(line).ok()?;
                        Some(CommittedPayload::$variant { $($field),* })
                    }
                )*
                _ => None,
            }
        }

        impl PartialEq for EventPayload {
            fn eq(&self, other: &Self) -> bool {
                match (self, other) {
                    (
                        Self::Unknown { r#type: left_type, raw: left_raw },
                        Self::Unknown { r#type: right_type, raw: right_raw },
                    ) => left_type == right_type && left_raw.get() == right_raw.get(),
                    (Self::Transient(left), Self::Transient(right)) => left == right,
                    (Self::Unknown { .. }, _)
                    | (_, Self::Unknown { .. })
                    | (Self::Transient(_), _)
                    | (_, Self::Transient(_)) => false,
                    _ => {
                        CommittedPayload::known(self) == CommittedPayload::known(other)
                    }
                }
            }
        }

        impl serde::Serialize for EventPayload {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: serde::Serializer,
            {
                match self {
                    Self::Transient(payload) => payload.serialize(serializer),
                    Self::Unknown { raw, .. } => {
                        let payload: serde_json::Map<String, Value> =
                            serde_json::from_str(raw.get())
                                .map_err(serde::ser::Error::custom)?;
                        serde::Serialize::serialize(&payload, serializer)
                    }
                    known => CommittedPayload::known(known)
                        .expect("a known committed payload")
                        .serialize(serializer),
                }
            }
        }

        impl<'de> serde::Deserialize<'de> for EventPayload {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                let mut value = Value::deserialize(deserializer)?;
                let tag = value
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or_else(|| serde::de::Error::missing_field("type"))?
                    .to_owned();
                // Schema v1 wrote the warning record under the undotted `warning`
                // tag. Upgrade it on read; v2 writes `session.warning`.
                if tag == "warning" {
                    if let Some(object) = value.as_object_mut() {
                        object.insert("type".to_owned(), Value::String("session.warning".to_owned()));
                    }
                    return serde_json::from_value::<CommittedPayload>(value)
                        .map(Into::into)
                        .map_err(serde::de::Error::custom);
                }
                // Schema v1 spelled the child spec's tool opt-out as `tools: false`.
                // Upgrade the spec object to the typed `no_tools` spelling.
                if tag == "child.spawned" {
                    if let Some(spec) = value
                        .get_mut("spec")
                        .and_then(Value::as_object_mut)
                    {
                        if let Some(tools) = spec.remove("tools") {
                            if tools.as_bool() == Some(false) {
                                spec.insert("no_tools".to_owned(), Value::Bool(true));
                            }
                        }
                    }
                }
                // Schema v2 and earlier wrote `model.response` in the Chat
                // Completions shape: `text`, `tool_calls`, and `reasoning`.
                // Upgrade it to ordered blocks on read.
                if tag == "model.response" {
                    if let Some(object) = value.as_object_mut() {
                        if !object.contains_key("blocks") {
                            let text = object
                                .remove("text")
                                .and_then(|value| value.as_str().map(str::to_owned))
                                .unwrap_or_default();
                            let reasoning = object
                                .remove("reasoning")
                                .and_then(|value| value.as_str().map(str::to_owned))
                                .filter(|text| !text.is_empty());
                            let calls = object
                                .remove("tool_calls")
                                .and_then(|value| serde_json::from_value::<Vec<ToolCall>>(value).ok())
                                .unwrap_or_default();
                            let mut blocks = Vec::new();
                            if let Some(reasoning) = reasoning {
                                blocks.push(AssistantBlock::reasoning(reasoning, None));
                            }
                            if !text.is_empty() {
                                blocks.push(AssistantBlock::text(text));
                            }
                            blocks.extend(calls.into_iter().map(AssistantBlock::ToolCall));
                            if let Ok(blocks) = serde_json::to_value(blocks) {
                                object.insert("blocks".to_owned(), blocks);
                            }
                        }
                    }
                }
                if TRANSIENT_EVENT_TYPES.contains(&tag.as_str()) {
                    return serde_json::from_value::<TransientPayload>(value)
                        .map(Self::Transient)
                        .map_err(serde::de::Error::custom);
                }
                if KNOWN_EVENT_TYPES.contains(&tag.as_str()) {
                    return serde_json::from_value::<CommittedPayload>(value)
                        .map(Into::into)
                        .map_err(serde::de::Error::custom);
                }
                let raw = serde_json::value::to_raw_value(&value)
                    .map_err(serde::de::Error::custom)?;
                Ok(Self::Unknown {
                    r#type: tag,
                    raw,
                })
            }
        }

        impl EventPayload {
            /// Every blob this record cites, so a copy of a log can hold each one it keeps.
            ///
            /// The match has no `_` arm on purpose: a new event does not compile until it says
            /// what it cites, or a fork would copy a record whose blob it does not hold.
            #[must_use]
            pub fn cited_blobs(&self) -> Vec<&BlobRef> {
            match self {
                Self::SessionCreated {
                    system_prompt_blob, ..
                }
                | Self::SessionResumed {
                    system_prompt_blob, ..
                }
                | Self::SessionReloaded {
                    system_prompt_blob, ..
                }
                | Self::PromptRenewed {
                    system_prompt_blob, ..
                } => vec![system_prompt_blob],
                Self::ModelRequest {
                    messages_blob,
                    tools_blob,
                    ..
                } => messages_blob.iter().chain(tools_blob).collect(),
                Self::ModelResponse { reply_blob, .. } => reply_blob.iter().collect(),
                // The files that came with a message or a command's result, which it cites and nothing else
                // holds. Only these: a file a hook adds to a request lives in that
                // request's `messages_blob`, which is copied but not opened.
                Self::UserMessage { content, .. }
                | Self::OutsideMessage { content, .. }
                | Self::MessageQueued {
                    attachments: content,
                    ..
                }
                | Self::ToolFinished { parts: content, .. } => content
                    .iter()
                    .filter_map(|part| match part {
                        ContentPart::Image { blob, .. }
                        | ContentPart::Document { blob, .. }
                        | ContentPart::Audio { blob, .. } => Some(blob),
                        ContentPart::Text { .. } => None,
                    })
                    .collect(),
                Self::PicturesShown { pictures, .. } => {
                    pictures.iter().map(|picture| &picture.blob).collect()
                }
                Self::DeveloperMessage { .. }
                | Self::QuestionAnswered { .. }
                | Self::AgentReport { .. }
                | Self::HookContext { .. }
                | Self::AgentDirected { .. }
                | Self::AgentDirections { .. }
                | Self::AgentQueued { .. }
                | Self::AgentEnded { .. }
                | Self::ModelChanged { .. }
                | Self::ModelBackupSkipped { .. }
                | Self::ReasoningChanged { .. }
                | Self::SessionRenamed { .. }
                | Self::ForkTaken { .. }
                | Self::ForkUntaken { .. }
                | Self::SessionReadOnly {}
                | Self::ProjectHeld { .. }
                | Self::ProjectReleased { .. }
                | Self::SessionOnlyCommand { .. }
                | Self::TurnStarted { .. }
                | Self::ThinkingDropped { .. }
                | Self::ModelRetry { .. }
                | Self::ModelError { .. }
                | Self::ModelSideRequest { .. }
                | Self::ModelUnfinished { .. }
                | Self::ToolStarted { .. }
                | Self::ToolVetoed { .. }
                | Self::ShellStarted { .. }
                | Self::ShellFinished { .. }
                | Self::PluginError { .. }
                | Self::HookCompleted { .. }
                | Self::SteerRefused { .. }
                | Self::MessageWithdrawn { .. }
                | Self::McpElicitationRequested { .. }
                | Self::McpElicitationResolved { .. }
                | Self::ChildSpawned { .. }
                | Self::ContextEdit { .. }
                | Self::TurnFinished { .. }
                | Self::CommandReaped { .. }
                | Self::CommandInvoked { .. }
                | Self::CommandFinished { .. }
                | Self::ApprovalRequested { .. }
                | Self::ApprovalResolved { .. }
                | Self::PermissionRequested { .. }
                | Self::PermissionResolved { .. }
                | Self::PermissionRemembered { .. }
                | Self::PermissionForgotten { .. }
                | Self::PermissionModeChanged { .. }
                | Self::BudgetChanged { .. }
                | Self::GrantRequested { .. }
                | Self::GrantResolved { .. }
                | Self::GrantForgotten { .. }
                | Self::QuestionRequested { .. }
                | Self::QuestionResolved { .. }
                | Self::Warning { .. }
                | Self::RunResult { .. }
                | Self::RunStarted { .. }
                | Self::RunEnded { .. }
                | Self::PluginEvent { .. }
                | Self::SessionMoved { .. }
                | Self::SessionAsked { .. }
                | Self::SessionQuestioned { .. }
                | Self::SessionHeld { .. }
                | Self::SessionSent { .. }
                | Self::SessionReleased { .. }
                | Self::Notice { .. }
                | Self::PermissionReviewed { .. }
                | Self::Transient(_)
                | Self::Unknown { .. } => Vec::new(),
            }
            }

    /// The line that tells a person about a backup model: that the session goes on with
    /// one, or that one was passed over. `None` for every other event.
    ///
    /// `main` is the session's main model as `provider/model`, when the reader knows it:
    /// going back to it is not told as going on with a backup. A model reads as `names`
    /// calls it, or as its ID.
    #[must_use]
    pub fn backup_note(&self, main: Option<&str>, names: &crate::ModelNames) -> Option<String> {
        match self {
            Self::ModelChanged {
                provider,
                model,
                reason: ModelChangeReason::Backup,
                from: Some(from),
                ..
            } => {
                let left = names.text(&format!("{}/{}", from.provider, from.model));
                let now = format!("{provider}/{model}");
                let named = names.text(&now);
                Some(if main == Some(now.as_str()) {
                    format!("{left} is not answering, back on {named}")
                } else {
                    format!("{left} is not answering, using {named} as your backup for now")
                })
            }
            Self::ModelBackupSkipped {
                provider,
                model,
                reason,
            } => {
                let skipped = names.text(&format!("{provider}/{model}"));
                Some(format!("Skipped {skipped}: {reason}"))
            }
            _ => None,
        }
    }

            /// The event type tag as it is written to the log.
            #[must_use]
            pub fn event_type(&self) -> &str {
                match self {
                    $(
                        Self::$variant { .. } => $tag,
                    )*
                    Self::Transient(payload) => payload.event_type(),
                    Self::Unknown { r#type, .. } => r#type,
                }
            }
        }

        #[cfg(feature = "schema")]
        impl schemars::JsonSchema for EventPayload {
            fn inline_schema() -> bool {
                true
            }

            fn schema_name() -> std::borrow::Cow<'static, str> {
                std::borrow::Cow::Borrowed("EventPayload")
            }

            fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
                let committed = CommittedPayload::json_schema(generator);
                let transient = TransientPayload::json_schema(generator);
                let (Some(committed_obj), Some(transient_obj)) =
                    (committed.as_object(), transient.as_object())
                else {
                    return committed;
                };
                let mut merged = committed_obj.clone();
                let mut options = committed_obj
                    .get("oneOf")
                    .and_then(|value| value.as_array())
                    .cloned()
                    .unwrap_or_default();
                options.extend(
                    transient_obj
                        .get("oneOf")
                        .and_then(|value| value.as_array())
                        .cloned()
                        .unwrap_or_default(),
                );
                if !options.is_empty() {
                    merged.insert("oneOf".to_owned(), options.into());
                }
                merged.into()
            }
        }
    };
}

macro_rules! transient_payload {
    ($(
        $(#[$meta:meta])*
        $variant:ident($tag:literal) {
            $($(#[$field_meta:meta])* $field:ident: $ty:ty),* $(,)?
        }
    ),* $(,)?) => {
        /// The broadcast-only payloads. None of these is ever written to a session
        /// log: streamed output is folded into the committed record that follows it.
        #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(tag = "type")]
        #[non_exhaustive]
        pub enum TransientPayload {
            $(
                $(#[$meta])*
                #[serde(rename = $tag)]
                $variant { $($(#[$field_meta])* $field: $ty),* },
            )*
        }

        impl TransientPayload {
            /// The event type tag as it is written to the wire.
            #[must_use]
            pub fn event_type(&self) -> &str {
                match self {
                    $(Self::$variant { .. } => $tag,)*
                }
            }
        }

        const TRANSIENT_EVENT_TYPES: &[&str] = &[$($tag),*];
    };
}

transient_payload! {
    /// Broadcast only: input steered into `from_turn` was not read by it and now
    /// opens `turn_id` as the next turn.
    SteeringRequeued("steering.requeued") { from_turn: TurnId, turn_id: TurnId },
    /// Broadcast only: the streamed reasoning, text, and tool-call fragments.
    ModelDelta("model.delta") {
        req_id: ReqId,
        /// Which block of the reply `reasoning` or `text` belongs to, for an
        /// endpoint that says: pieces of one kind with the same number join.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        block: Option<u32>,
        /// What the model is thinking before it answers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_call_delta: Option<ToolCallDelta>,
        /// Provider metadata for the chunk that carried this delta.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        opaque: Option<ProviderOpaque>,
    },
    /// Broadcast only: output as it arrives.
    ToolOutput("tool.output") { call_id: CallId, data: String },
    /// Broadcast only: a command's output as it arrives, already redacted.
    ShellOutput("shell.output") { shell_id: CallId, data: String },
    /// Broadcast only: something a plugin is busy with now. The `session.notice` or
    /// warning that says how it went takes its place, so it is never logged: a log
    /// must not say that something is running which no longer is.
    Progress("session.progress") { kind: NoticeKind, message: String },
    /// Broadcast only: the messages that wait to be read, whole, each time the list
    /// changes.
    QueueChanged("queue.changed") {
        queue: Vec<QueuedInput>,
        /// Those left from when the session was last open, which wait for a person.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unsent: Vec<UnsentInput>,
    },
    /// Broadcast only: the session needs its owner, stopped with an error, or has
    /// finished. A session with nobody to tell, such as a headless run's, sends none.
    Attention("session.attention") {
        kind: AttentionKind,
        /// What to show, which is one of a few fixed lines and never holds a command, a
        /// question, or an answer.
        line: String,
        /// How long the work took, on `finished`: from the owner's last message that was
        /// read, by the session or by an agent, or from the last agent they started.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        work_ms: Option<u64>,
        /// How many agents of the session ended during the work, on `finished`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agents: Option<usize>,
    },
}

event_payload! {
    SessionCreated("session.created") {
        schema_version: u32,
        session_id: SessionId,
        @serde(default, skip_serializing_if = "Option::is_none")
        parent_id: Option<SessionId>,
        /// How many spawns separate this session from one a person started.
        @serde(default)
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
        /// What the prompt was put together from. Absent where a reader finds it in an
        /// earlier record of the same prompt, and in a log written before it was kept.
        @serde(default, skip_serializing_if = "Option::is_none")
        system_prompt_layout: Option<PromptLayout>,
        /// The effort the session started on, when its model supports effort
        /// control. Absent means the model's default or no control at all.
        @serde(default, skip_serializing_if = "Option::is_none")
        reasoning_effort: Option<ReasoningEffort>,
        /// The session and turn this one was copied from, when it is a fork.
        /// Absent for a session started from nothing.
        @serde(default, skip_serializing_if = "Option::is_none")
        forked_from: Option<ForkedFrom>,
        /// The automation that started this session. A fork of it was started by a person.
        @serde(default, skip_serializing_if = "Option::is_none")
        automation: Option<AutomationRun>,
        /// What a plugin opened it for, whose [commands for that](crate::Command::purpose) it
        /// has. A fork of it has none.
        @serde(default, skip_serializing_if = "Option::is_none")
        purpose: Option<String>,
        /// What the person or program used that started it. Absent for one from before this
        /// was recorded, and for an agent's.
        @serde(default, skip_serializing_if = "Option::is_none")
        source: Option<SessionSource>,
        /// Whether it began as a chat, in a folder of its own that is no project.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        chat: bool,
        /// The session whose `/handoff` wrote the first message of this one, for the owner
        /// to edit. Nothing else of that session is here. A fork of this one has none.
        @serde(default, skip_serializing_if = "Option::is_none")
        handed_off_from: Option<SessionId>,
    },
    /// A stored session was opened again. It carries everything the rest of the
    /// log cannot be trusted for after a crash: what was recovered, and the
    /// prompt and model this run is using.
    SessionResumed("session.resumed") {
        /// The event-log schema version that wrote this record. A resumed run's
        /// `--json` stream starts here, so it is the stream's schema version too.
        /// A record written before this field existed reads as the current schema.
        @serde(default = "schema_version")
        schema_version: u32,
        /// Committed events the log held when it was opened, including the ones
        /// recovery synthesized.
        recovered_events: u64,
        /// Bytes dropped from a torn tail, so a reader can say a line was lost.
        dropped_bytes: u64,
        servo_version: String,
        system_prompt_sha256: Sha256Hex,
        system_prompt_blob: BlobRef,
        /// What the prompt was put together from. Absent where a reader finds it in an
        /// earlier record of the same prompt, and in a log written before it was kept.
        @serde(default, skip_serializing_if = "Option::is_none")
        system_prompt_layout: Option<PromptLayout>,
        /// Present only when this run's model differs from the one the log
        /// recorded, which is what `-m` on a resume does.
        @serde(default, skip_serializing_if = "Option::is_none")
        model: Option<String>,
        @serde(default, skip_serializing_if = "Option::is_none")
        provider: Option<String>,
        /// The effort this run resumed on, when it differs from what the log
        /// recorded because `--effort` named one. Absent leaves the recorded
        /// effort in place.
        @serde(default, skip_serializing_if = "Option::is_none")
        reasoning_effort: Option<ReasoningEffort>,
        /// The executor commands run under from here on. Absent in a log written before it
        /// was kept.
        @serde(default, skip_serializing_if = "Option::is_none")
        executor: Option<String>,
    },
    /// The model this session asks changed mid-run.
    ///
    /// It is its own event rather than a second `session.resumed` because the
    /// switch is not a resume: nothing was recovered, and the turns before it
    /// still belong to the model that made them. A reader takes the latest one
    /// as what the session uses now, which is what a resume starts from.
    ModelChanged("model.changed") {
        /// The configured endpoint name, not the encoder.
        provider: String,
        model: String,
        /// The encoder implementation serving `provider`. A switch may cross
        /// encoders, and the transcript is servo's own, so it re-encodes.
        api: String,
        /// Who or what chose it. Absent means the owner did.
        @serde(default, skip_serializing_if = "ModelChangeReason::is_owner")
        reason: ModelChangeReason,
        /// For a backup, the model that could not be reached.
        @serde(default, skip_serializing_if = "Option::is_none")
        from: Option<ModelRef>,
        /// For a backup, how that model failed.
        @serde(default, skip_serializing_if = "Option::is_none")
        error_kind: Option<ErrorKind>,
    },
    /// A backup model was passed over, because the session could not have gone on
    /// with it.
    ModelBackupSkipped("model.backup_skipped") {
        provider: String,
        model: String,
        /// Why, as the owner is told.
        reason: String,
    },
    /// An explicit reload rebuilt the session's prompt and contributions.
    SessionReloaded("session.reloaded") {
        /// The sha256 of the prompt the session goes on with, which is the one it had
        /// where the model can be told what changed instead.
        system_prompt_sha256: Sha256Hex,
        /// That prompt's blob.
        system_prompt_blob: BlobRef,
        /// What the prompt was put together from. Absent where a reader finds it in an
        /// earlier record of the same prompt, and in a log written before it was kept.
        @serde(default, skip_serializing_if = "Option::is_none")
        system_prompt_layout: Option<PromptLayout>,
        /// The enabled plugins after the reload.
        plugins: Vec<PluginRef>,
        /// The encoder serving the session's provider from here on. A reload
        /// keeps the provider and model names, and the config behind them may
        /// have changed. Absent leaves the recorded one in place.
        @serde(default, skip_serializing_if = "Option::is_none")
        api: Option<String>,
        /// The executor commands run under from here on, on the same terms.
        @serde(default, skip_serializing_if = "Option::is_none")
        executor: Option<String>,
        /// The reload also withdrew the effort override, because the reloaded
        /// model does not declare it. Part of this record rather than a
        /// `reasoning.changed` after it, so a log never holds the reload
        /// without the withdrawal.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        reasoning_effort_cleared: bool,
    },
    /// The system prompt was written again, with what the model had been told of its
    /// changes in it, because nothing the provider had cached was left to keep.
    PromptRenewed("prompt.renewed") {
        system_prompt_sha256: Sha256Hex,
        system_prompt_blob: BlobRef,
        system_prompt_layout: PromptLayout,
    },
    /// The effort the session asks its model for changed mid-run.
    ReasoningChanged("reasoning.changed") {
        /// The effort the next request carries, or absent to return to the
        /// model's own default (or no effort control at all).
        @serde(default, skip_serializing_if = "Option::is_none")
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
    SessionRenamed("session.renamed") {
        /// The name as it is shown: trimmed, with no control characters, and cut
        /// to the length a title is shown at.
        title: String,
        /// The name came from the summarizer model, not from a person.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        generated: bool,
    },
    /// The model of another session of the owner's asked something, and a copy of this one
    /// answered. This session's model reads neither.
    SessionAsked("session.asked") {
        from: SessionId,
        /// What that session was called then.
        @serde(default, skip_serializing_if = "Option::is_none")
        title: Option<String>,
        question: String,
        duration_ms: u64,
        /// Why there was no answer, when there was none.
        @serde(default, skip_serializing_if = "Option::is_none")
        problem: Option<String>,
    },
    /// This session's model asked the session `to`. How often it did without a word from the
    /// owner is counted by these.
    SessionQuestioned("session.questioned") {
        to: SessionId,
    },
    /// The session `from` wrote to this one, which is held to its limits too from here on.
    SessionHeld("session.held") {
        from: SessionId,
        /// What that session was called then.
        @serde(default, skip_serializing_if = "Option::is_none")
        title: Option<String>,
        limits: SessionLimits,
        /// The permission mode that the one in `limits` takes the place of, when that is
        /// stricter.
        @serde(default, skip_serializing_if = "Option::is_none")
        instead_of: Option<PermissionMode>,
    },
    /// This session's model wrote to the session `to`. How many messages went between the two
    /// is counted by these and by `session.held`.
    SessionSent("session.sent") {
        to: SessionId,
    },
    /// The owner wrote, so no other session's limits hold any more.
    SessionReleased("session.released") {
        /// The permission mode that is in force from here on.
        mode: PermissionMode,
    },
    /// The owner gave a stored, closed session another folder. Its folder is the
    /// `to` of the last one, else that of `session.created`, which is never
    /// rewritten. A move is not activity: a listing does not date a session by it.
    SessionMoved("session.moved") {
        /// The folder it had, absolute.
        from: String,
        /// The folder it has now, absolute.
        to: String,
        /// Where a fork went when it was made. Absent when the owner moved the session.
        @serde(default, skip_serializing_if = "Option::is_none")
        fork: Option<ForkWorkspace>,
    },
    /// What was new in the worktree of this fork went into the files of the checkout it was
    /// forked from, uncommitted. What is new after it is what `snapshot` does not have.
    ForkTaken("fork.taken") {
        /// The commit that holds the files of the fork as they were.
        snapshot: String,
        /// The top of the checkout they went into, absolute.
        to: String,
        /// The files that were changed, by their paths in it.
        files: Vec<String>,
    },
    /// The last take that still stood was reversed, so its changes can be taken again.
    ForkUntaken("fork.untaken") {
        /// The commit that take had.
        snapshot: String,
    },
    /// The session was started, or resumed, as one that may not write to its project, and a
    /// resume keeps it to that. The sandbox enforces it where it can. One a fork copied from
    /// its source says nothing of the fork.
    SessionReadOnly("session.read_only") {},
    /// The session was started with one command of a plugin and no other, and a resume keeps
    /// it to that. One a fork copied from its source says nothing of the fork.
    SessionOnlyCommand("session.only_command") {
        command: String,
    },
    /// A plugin keeps the session's commands from changing its project, as in plan mode, until
    /// [`ProjectReleased`](Self::ProjectReleased). The later of the two decides after a
    /// resume. One a fork copied from its source says nothing of the fork.
    ProjectHeld("project.held") {
        plugin: String,
        /// What a command that cannot write there is told.
        why: String,
        /// Where it can write instead, before the folders.
        places: Vec<String>,
        /// Whether a sandbox enforces it.
        enforced: bool,
        /// The folders of the project that stay writable because git ignores them, relative
        /// to the session's folder where they are below it.
        folders: Vec<String>,
    },
    /// The commands can change the project again.
    ProjectReleased("project.released") {
        plugin: String,
    },
    UserMessage("user.message") {
        msg_id: MsgId,
        content: Vec<ContentPart>,
        /// What the owner typed, before hooks and expansion added to it. Absent when
        /// that is all the content is, or nobody typed it.
        @serde(default, skip_serializing_if = "Option::is_none")
        typed: Option<String>,
        /// Whether the content began as a handoff that a model wrote and the owner sent.
        /// `typed` is then what they asked for with it, which can be nothing, and only that
        /// counts as their word.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        drafted: bool,
        /// Which bytes of `typed`, or of the text when that is absent, came from the owner's
        /// keyboard or from Servo's own voice input. Absent for a message of a program and in
        /// a log from before this was kept, and then nothing says that the words are theirs.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        keyed: Vec<Range<usize>>,
        /// Delivered into a turn that was already running, rather than opening
        /// one. Absent for the message that starts a turn, so a log written before
        /// steering existed reads as it always did.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        steered: bool,
        /// What the message was queued as, when `message.queued` recorded it. It is no
        /// longer queued from here on, and a record of its own would leave a crash
        /// between the two in which the message is sent twice.
        @serde(default, skip_serializing_if = "Option::is_none")
        queue_id: Option<QueueId>,
    },
    /// Text that somebody handed to the session and said is not their own, such as an
    /// issue or an email. It is not the owner speaking: it names no session title, and
    /// nothing takes it for something they asked for.
    OutsideMessage("outside.message") {
        msg_id: MsgId,
        /// As the model reads it. The first and the last part are Servo's: they say where
        /// the text came from, and hold a token that it cannot know. Between them are the
        /// files and the text, which [`outside_words`](crate::outside_words) reads.
        content: Vec<ContentPart>,
        /// What the sender calls the place it came from.
        from: String,
        /// Delivered into a turn that was already running, rather than opening one.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        steered: bool,
        /// What it was queued as, as in `user.message`.
        @serde(default, skip_serializing_if = "Option::is_none")
        queue_id: Option<QueueId>,
    },
    /// A person's message that the model has not read. It is written before its sender
    /// is told that the session has it, so it outlives the process.
    ///
    /// The message waits until a `user.message` or an `outside.message` names its
    /// `queue_id` or a `message.withdrawn` does. When the log ends before that, it was never sent, and
    /// opening the session again does not send it. Sending it then, while a turn runs,
    /// queues it again under the same id, which moves it to where it waits from now on.
    MessageQueued("message.queued") {
        queue_id: QueueId,
        /// As it was typed, redacted.
        text: String,
        /// The files that came with it.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        attachments: Vec<ContentPart>,
        /// Where in `text` the person typed the name of a file or a skill, in bytes. What
        /// they name is read when the turn that carries the message starts, so only
        /// `user.message` holds it.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        expand: Vec<Range<usize>>,
        /// What came from the keyboard, as in `user.message`.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        keyed: Vec<Range<usize>>,
        /// Lines of files that the person selected, redacted.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        excerpts: Vec<Excerpt>,
        /// What came with it and is not its sender's, redacted. Each is an
        /// `outside.message` once the message is read.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        beside: Vec<OutsideText>,
        /// It was left for the turn that was running, which reads it at its next round,
        /// rather than for a turn of its own.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        steering: bool,
        /// It went ahead of the turns that waited, rather than behind them.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        front: bool,
        /// The line as the person typed it, when `text` is not that.
        @serde(default, skip_serializing_if = "Option::is_none")
        typed: Option<String>,
        /// Where the text came from, when it is not the sender's own. The model then reads
        /// it as an `outside.message`.
        @serde(default, skip_serializing_if = "Option::is_none")
        from: Option<String>,
        /// The turn that was to read it, when its sender chose the `queue_id`. A sender that
        /// heard no answer asks again with the same one, also after the session was closed.
        @serde(default, skip_serializing_if = "Option::is_none")
        reader: Option<TurnId>,
    },
    /// A queued message left the queue without being sent.
    MessageWithdrawn("message.withdrawn") {
        queue_id: QueueId,
        why: Withdrawal,
    },
    /// A steered input was refused by a `user_message` hook, or for a skill it names that
    /// could not be loaded, before it was committed. The surface drops that input from its
    /// steering dock; what was queued behind it remains for the task that drives the
    /// session to queue.
    SteerRefused("steer.refused") {
        turn_id: TurnId,
    },
    /// Instruction text the harness delivered to the model on its own, such as
    /// a background job's wake-up. It is conversation, but not words a person
    /// typed: it runs no `UserMessage` hooks and names no session title.
    ///
    /// `trigger` names what activated the harness when it spoke on its own;
    /// absent for a developer message that was not a wake.
    DeveloperMessage("developer.message") {
        msg_id: MsgId,
        content: String,
        @serde(default, skip_serializing_if = "Option::is_none")
        trigger: Option<WakeTrigger>,
        /// Whether it reached a turn that was already running, rather than
        /// opening one.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        steered: bool,
        /// Whether only the model needs it, because the owner sees what it says in another
        /// way. A surface shows no line for it.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        quiet: bool,
        /// What it says is no longer as the system prompt has it.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        prompt_changes: Vec<PromptPart>,
    },
    /// What agents answered, read by the model right after the developer message
    /// that says they ended. It is not the owner speaking: it runs no
    /// `UserMessage` hooks and names no session title. An agent's answer has been
    /// delivered exactly when a record like this names it.
    AgentReport("agent.report") {
        msg_id: MsgId,
        content: String,
        agents: Vec<crate::ReportedAgent>,
    },
    /// What a configured hook gave the model to read: text that it added, or at
    /// `pre_turn_end` why it kept the turn going. It is not the owner speaking: it runs no
    /// `UserMessage` hooks and names no session title.
    HookContext("hook.context") {
        msg_id: MsgId,
        /// The point the hook ran at.
        event: HookPoint,
        /// `<type>#<index>`, as `hook.completed` names it.
        handler: String,
        /// What a person knows the hook by, such as the name of its script.
        name: String,
        /// The text between two lines with a token, which
        /// [`hook_words`](crate::hook_words) reads.
        content: String,
        /// Whether only the model needs it, because the owner sees what it is about in
        /// another way. A surface shows no line for it.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        quiet: bool,
    },
    /// The owner started an agent of this session or told it something, past this session's
    /// model. It adds nothing to the conversation: the `agent.directions` that names its
    /// `seq` does, and until there is one the model has not been told.
    AgentDirected("agent.directed") {
        id: String,
        label: String,
        /// Whether it was started, rather than told something.
        started: bool,
        /// What the agent was told, redacted.
        text: String,
    },
    /// What the owner told agents, read by the model right after the developer message
    /// that says which agents. The words are the owner's, but not to this session: it runs
    /// no `UserMessage` hooks and names no session title.
    AgentDirections("agent.directions") {
        msg_id: MsgId,
        /// One part for each record in `directed`, in that order.
        content: Vec<ContentPart>,
        /// The `seq` of each `agent.directed` it tells of.
        directed: Vec<u64>,
    },
    TurnStarted("turn.started") {
        turn_id: TurnId,
    },
    ModelRequest("model.request") {
 turn_id: TurnId,
        req_id: ReqId,
        attempt: u32,
        provider: String,
        api: String,
        encoder_version: u32,
        model: String,
        /// The effort the request asked for, when one was in force.
        @serde(default, skip_serializing_if = "Option::is_none")
        reasoning_effort: Option<ReasoningEffort>,
        /// Whether the encoder marked the request for the provider's prompt
        /// cache. Only the fact is recorded: the markers themselves are part of
        /// the wire bytes and never of the transcript. Absent means no markers.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        cache_markers: bool,
        /// The wire dialect the encoder wrote the request in, kept so a replay
        /// builds the same bytes without asking config or the catalog again.
        /// Absent means the default, which is how every earlier log reads.
        @serde(default, skip_serializing_if = "Dialect::is_default")
        dialect: Dialect,
        /// The output limit sent when `params` sets none, for an API that
        /// requires one.
        @serde(default, skip_serializing_if = "Option::is_none")
        max_output_tokens: Option<u64>,
        /// How long the provider keeps the cache entries `cache_markers` asked
        /// for. Absent means its default.
        @serde(default, skip_serializing_if = "Option::is_none")
        cache_ttl: Option<CacheTtl>,
        /// How many bytes of the system prompt were marked to be cached on their
        /// own, since sessions in other folders send them too. Recorded only with
        /// `cache_markers`.
        @serde(default, skip_serializing_if = "Option::is_none")
        shared_prompt: Option<u64>,
        /// The conversation whose prompt cache the request was sent under: this
        /// session's, or that of the session it was forked from or started by.
        /// Recorded for an API that takes such a key.
        @serde(default, skip_serializing_if = "Option::is_none")
        cache_key: Option<String>,
        /// A digest of the conversation as sent: the system prompt, the tools,
        /// every message, and which reasoning went back. A later request sends
        /// this reply's reasoning only where it matches. Recorded for an API that
        /// rejects reasoning when anything before it changed.
        @serde(default, skip_serializing_if = "Option::is_none")
        thinking_digest: Option<Sha256Hex>,
        /// The transcript message ids this request cites, as schema v1-v3
        /// recorded them. Schema v4 records [`message_count`] and
        /// [`message_ids_hash`] instead; old logs remain readable.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        message_ids: Vec<MsgId>,
        /// How many identified messages the transcript held when the request was
        /// built.
        @serde(default, skip_serializing_if = "is_zero_u64")
        message_count: u64,
        /// A rolling hash of the identified message ids in transcript order.
        @serde(default = "message_ids_hash_seed")
        message_ids_hash: u64,
        /// The context policy that shaped the request's message view.
        @serde(default, skip_serializing_if = "Option::is_none")
        context_policy: Option<String>,
        /// How many context edits were in force when the view was built.
        @serde(default, skip_serializing_if = "is_zero_u64")
        context_edits: u64,
        /// What differs between the messages sent and the ones the log gives, as
        /// `{"changes":[{"at":N,"removed":N,"messages":[...]}]}`. Each change
        /// puts its messages where the log's view has `removed` messages from
        /// index `at` on.
        ///
        /// The transcript the count and hash cite is what was sent unless a
        /// hook, redaction, or a context policy that cannot be replayed changed
        /// it. Absent means the transcript and `context_policy` fully determine
        /// the message list. Older logs cite the JSON array of every message
        /// sent instead.
        @serde(default, skip_serializing_if = "Option::is_none")
        messages_blob: Option<BlobRef>,
        /// The tool list a hook left in the request, as the JSON array of the
        /// `ToolDefinition` list, when the hook changed it. Absent means the
        /// built-in `bash` schema.
        @serde(default, skip_serializing_if = "Option::is_none")
        tools_blob: Option<BlobRef>,
        params: Map<String, Value>,
        system_prompt_sha256: Sha256Hex,
        body_sha256: Sha256Hex,
        body_len: u64,
    },
    /// The provider rejected reasoning that was sent back, so none recorded up to
    /// and including the reply `through` is sent again. `req_id` is the rejected
    /// request.
    ThinkingDropped("thinking.dropped") {
        req_id: ReqId,
        through: MsgId,
    },
    ModelRetry("model.retry") {
        req_id: ReqId,
        /// The attempt that failed, counting from 1.
        attempt: u32,
        /// How many attempts the request gets, counting the first. Absent on a log
        /// written before it was recorded.
        @serde(default, skip_serializing_if = "Option::is_none")
        max_attempts: Option<u32>,
        error_kind: ErrorKind,
        @serde(default, skip_serializing_if = "Option::is_none")
        status: Option<u16>,
        retry_in_ms: u64,
        /// Why the attempt failed, in the words `model.error` would use. Absent on a
        /// log written before it was recorded.
        @serde(default, skip_serializing_if = "Option::is_none")
        message: Option<String>,
    },
    ModelResponse("model.response") {
        req_id: ReqId,
        msg_id: MsgId,
        /// The reply's ordered blocks, with any provider metadata each carries.
        blocks: Vec<AssistantBlock>,
        /// The structured entries of this reply's reasoning, verbatim, for an
        /// endpoint that sends them. The next request echoes them back unchanged
        /// where its dialect asks for that, so they are recorded rather than
        /// rebuilt from the reasoning blocks.
        @serde(default, skip_serializing_if = "Option::is_none")
        reasoning_details: Option<Vec<Value>>,
        /// The field the reasoning arrived in, when not `reasoning_content`, so a
        /// resumed session echoes it the way the live one did.
        @serde(default, skip_serializing_if = "Option::is_none")
        reasoning_field: Option<ReasoningField>,
        /// Who the endpoint says served this reply. Event-only: it is a fact
        /// about the wire reply, not part of what the transcript replays.
        @serde(default, skip_serializing_if = "Option::is_none")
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
        @serde(default, skip_serializing_if = "Option::is_none")
        thought_ms: Option<u64>,
        finish_reason: FinishReason,
        usage: Usage,
        latency_ms: u64,
        /// The blob holding Servo's decoded reply shape, written by schema
        /// v1-v3. Schema v4 records only [`reply_sha256`]: the inline blocks,
        /// finish reason, and usage already hold the reply, so storing it twice
        /// spent a file and an fsync per round. The alias keeps old `raw_blob`
        /// logs readable.
        @serde(default, alias = "raw_blob", skip_serializing_if = "Option::is_none")
        reply_blob: Option<BlobRef>,
        /// The sha256 of the canonical parsed reply (`ParsedReply` JSON bytes),
        /// recorded without storing those bytes a second time.
        @serde(default, skip_serializing_if = "Option::is_none")
        reply_sha256: Option<Sha256Hex>,
        interrupted: bool,
    },
    /// A request the harness sent beside the conversation and got an answer to,
    /// such as a compaction summary. It belongs to no turn and nothing of it is in
    /// the transcript; it is recorded so what it used is counted.
    ModelSideRequest("model.side_request") {
        req_id: ReqId,
        /// What it was for, such as `compaction`.
        purpose: String,
        provider: String,
        model: String,
        finish_reason: FinishReason,
        usage: Usage,
        latency_ms: u64,
        /// How long the provider was asked to keep what the request wrote to its cache.
        @serde(default, skip_serializing_if = "Option::is_none")
        cache_ttl: Option<CacheTtl>,
    },
    /// One try of a request that went out and ended before the provider said what it
    /// used: interrupted, broken off, or not answered in time. The provider may bill it
    /// all the same.
    ModelUnfinished("model.unfinished") {
        /// That of the `model.request`, or a new one for a request beside the
        /// conversation.
        req_id: ReqId,
        /// As in `model.side_request`. Absent for a request of the conversation.
        @serde(default, skip_serializing_if = "Option::is_none")
        purpose: Option<String>,
        provider: String,
        model: String,
        /// An estimate, except for what the provider had already said.
        usage: Usage,
        @serde(default, skip_serializing_if = "Option::is_none")
        cache_ttl: Option<CacheTtl>,
    },
    ModelError("model.error") {
        req_id: ReqId,
        error_kind: ErrorKind,
        @serde(default, skip_serializing_if = "Option::is_none")
        status: Option<u16>,
        message: String,
    },
    ToolStarted("tool.started") {
        call_id: CallId,
        /// The model's one-line, human-readable label for the command. It is what
        /// a person reads instead of the command text.
        description: String,
        command: String,
        timeout_s: u64,
        @serde(default, skip_serializing_if = "Option::is_none")
        shell: Option<String>,
        /// Why it was let run. Absent when a plugin answered the question about it, and in
        /// a log that was written before this was recorded.
        @serde(default, skip_serializing_if = "Option::is_none")
        allowed: Option<Allowance>,
    },
    ToolFinished("tool.finished") {
        call_id: CallId,
        @serde(flatten)
        outcome: ExecOutcome,
        /// The named shell the call ran in started clean, because the session
        /// held nothing under that name.
        shell_reset: bool,
        @serde(default, skip_serializing_if = "Option::is_none")
        cwd: Option<String>,
        @serde(flatten)
        shell: ShellRecord,
        /// The pictures that its commands handed to the model, which reads them after the
        /// output.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        parts: Vec<ContentPart>,
        /// What hooks recorded about the result, after redaction.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        annotations: Vec<OutputAnnotation>,
    },
    /// Pictures that one command of a `bash` call showed the user, side by side. It stands
    /// right after the call's `tool.finished`. The model does not see them.
    PicturesShown("pictures.shown") {
        call_id: CallId,
        pictures: Vec<UserPicture>,
        /// They are a before and an after with the same proportions, to lay over each other.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        compare: bool,
    },
    /// A `bash` call a hook refused. It stands in for the `tool.finished` the
    /// call never earned, so the transcript pairs the call with a result and the
    /// model is told who refused it. There is no `tool.started`: the command was
    /// never run.
    ToolVetoed("tool.vetoed") {
        call_id: CallId,
        /// The plugin that refused it, by id.
        plugin: String,
        /// Why, in the plugin's own words.
        reason: String,
        /// What the model reads of it, which starts with `Not run:`. A log from before this
        /// was written down has none, and there the model read
        /// `denied by <plugin>: <reason>`.
        @serde(default, skip_serializing_if = "Option::is_none")
        content: Option<String>,
    },
    /// A command a person asked the session to run, outside any turn. The model
    /// did not call it, so it has no `call_id` and no reply announcing it: the id
    /// is the session's own, minted as `shell_<n>` from the counter messages and
    /// turns share.
    ShellStarted("shell.started") {
        shell_id: CallId,
        command: String,
        timeout_s: u64,
    },
    /// How that command ended, and the message it became. It is the one record a
    /// fold reads: it folds to a user message the model reads before its next turn,
    /// addressed by `msg_id` the way a `user.message` is.
    ShellFinished("shell.finished") {
        shell_id: CallId,
        /// The message this result folds to, so `context.edit` can drop or
        /// summarize it.
        msg_id: MsgId,
        /// The command as it was recorded, after redaction.
        command: String,
        @serde(flatten)
        outcome: ExecOutcome,
    },
    /// A plugin's hook raised, panicked, ran past its timeout, or answered
    /// something its point cannot honour, so how it answered cannot be trusted.
    /// A fail-closed hook stays active and stops or denies where its point can;
    /// a fail-open hook is off for the rest of the session and the point goes
    /// on. One fault names one plugin once, and its changes are discarded.
    PluginError("plugin.error") {
        plugin: String,
        point: HookPoint,
        message: String,
    },
    /// One configured hook handler finished its invocation.
    HookCompleted("hook.completed") {
        event: HookPoint,
        handler: String,
        outcome: String,
        duration_ms: u64,
        @serde(default, skip_serializing_if = "Option::is_none")
        reason: Option<String>,
    },
    /// An MCP server asked the session to elicit input.
    McpElicitationRequested("mcp.elicitation.requested") {
        server: String,
        request_id: String,
        mode: String,
        message: String,
    },
    /// An MCP elicitation was resolved.
    McpElicitationResolved("mcp.elicitation.resolved") {
        server: String,
        request_id: String,
        mode: String,
        action: String,
        source: String,
        @serde(default, skip_serializing_if = "Option::is_none")
        reason: Option<String>,
    },
    /// A plugin started a child session. Not a transcript event: the child has its
    /// own log, and the parent records only that it exists.
    ChildSpawned("child.spawned") {
        child_id: SessionId,
        kind: ChildKind,
        /// The spec it was started with, typed so readers do not parse an
        /// unvalidated JSON value.
        spec: ChildSpawnSpec,
        /// The id of the agent this session belongs to, when it is one.
        @serde(default, skip_serializing_if = "Option::is_none")
        agent_id: Option<String>,
    },
    /// An agent was started, or one that had ended was continued: `spec.task` is
    /// what it was told. The last one before an `agent.ended` holds what the agent
    /// may do, so a definition edited later cannot widen a stored agent.
    AgentQueued("agent.queued") {
        id: String,
        label: String,
        spec: ChildSpawnSpec,
    },
    /// An agent stopped working. One whose last `agent.queued` has no such record
    /// after it was cut off by a crash.
    AgentEnded("agent.ended") {
        id: String,
        state: crate::AgentState,
        /// Its session. Absent for an agent that never got one.
        @serde(default, skip_serializing_if = "Option::is_none")
        child_id: Option<SessionId>,
        /// The turn that ended. Absent when none ran.
        @serde(default, skip_serializing_if = "Option::is_none")
        turn: Option<TurnId>,
        /// Whether nothing is owed to this session about it: the call that started
        /// it printed the answer, or this session stopped it itself. Otherwise an
        /// `agent.report` that names it has to follow.
        reported: bool,
    },
    /// A change to the model's view of the transcript, applied by the context
    /// policy both live and when the log is read back.
    ///
    /// The ids name logged messages. A tool result has none: it is edited with
    /// the assistant message that made its call.
    ContextEdit("context.edit") {
        @serde(flatten)
        edit: crate::ContextEdit,
    },
    TurnFinished("turn.finished") {
        turn_id: TurnId,
        reason: TurnReason,
        @serde(default, skip_serializing_if = "Option::is_none")
        stopped_by: Option<StoppedBy>,
    },
    /// A process group a dead process left behind, and what this run did with
    /// it. The transcript's own account of that turn is a deliberate silence -
    /// the result says the turn was interrupted and claims nothing about the
    /// shell - so this is where the fact is kept.
    CommandReaped("command.reaped") {
        /// The process group the record named.
        pid: u32,
        outcome: ReapOutcome,
        /// Why nothing was signalled. Present exactly when `unverified`.
        @serde(default, skip_serializing_if = "Option::is_none")
        reason: Option<String>,
        /// The descendant session the group belonged to. Present only when the
        /// group was one a resumed session settled on behalf of a descendant;
        /// absent means the command was this session's own.
        @serde(default, skip_serializing_if = "Option::is_none")
        session_id: Option<SessionId>,
    },
    /// A plugin command a `servo` shim asked the session to run. It nests inside
    /// the `tool.started`/`tool.finished` pair of the bash call that ran it, and
    /// `call_id` is absent when no bash call hosted the invocation.
    CommandInvoked("command.invoked") {
        @serde(default, skip_serializing_if = "Option::is_none")
        call_id: Option<CallId>,
        invocation_id: InvocationId,
        name: String,
        argv: Vec<String>,
    },
    /// How that invocation ended, and how long it took. One `command.invoked` has
    /// exactly one of these: an invocation that panicked is closed by the
    /// dispatcher's own recovery, not left open.
    CommandFinished("command.finished") {
        invocation_id: InvocationId,
        exit_code: i32,
        duration_ms: u64,
    },
    /// Something needs a decision before the call can go on.
    ApprovalRequested("approval.requested") {
        approval_id: ApprovalId,
        call_id: CallId,
        /// What is being asked, typed rather than an open string.
        detail: Escalation,
    },
    /// The decision on one request.
    ApprovalResolved("approval.resolved") {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        by: ApprovalBy,
    },
    /// A model reviewed a line in the permission mode `auto`, or the line was flagged
    /// unreviewed because nobody could read it.
    PermissionReviewed("permission.reviewed") {
        /// The call the line belongs to. Absent for a job.
        @serde(default, skip_serializing_if = "Option::is_none")
        call_id: Option<CallId>,
        /// The whole line, after redaction.
        line: String,
        /// How much the reviewer was shown.
        context: ReviewContext,
        /// Empty when the review failed or none was made.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        answers: Vec<ReviewAnswer>,
        /// The probability from which a decision model's answer counted as a yes.
        @serde(default, skip_serializing_if = "Option::is_none")
        flag_above: Option<f64>,
        result: ReviewResult,
        /// Why it was flagged.
        @serde(default, skip_serializing_if = "Option::is_none")
        reason: Option<String>,
        /// The version of the questions' wording. 0 when none was asked.
        @serde(default)
        wording: u32,
        latency_ms: u64,
        /// The `model.side_request` records of the review.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        req_ids: Vec<ReqId>,
        /// What went wrong, for a review that failed.
        @serde(default, skip_serializing_if = "Option::is_none")
        error: Option<String>,
    },
    /// A line needs permission before it runs. Nothing of it has started, unless
    /// `rerun` says otherwise.
    PermissionRequested("permission.requested") {
        permission_id: PermissionId,
        /// The call the line belongs to. Absent for a Servo command that was
        /// invoked outside a call the session is still running.
        @serde(default, skip_serializing_if = "Option::is_none")
        call_id: Option<CallId>,
        /// The whole line, after redaction.
        line: String,
        /// The commands and files that raised the question. For a line that could
        /// not be read, the ones that were found in it, which may be none.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        items: Vec<PermissionItem>,
        /// Why the line could not be read. It can then only be refused or run
        /// once, because no glob describes it.
        @serde(default, skip_serializing_if = "Option::is_none")
        unreadable: Option<String>,
        /// The line already ran once and was stopped at a guarded file, so
        /// allowing it runs the whole of it again.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        rerun: bool,
        /// The agent that asks, when the question comes from one below the session
        /// that records it.
        @serde(default, skip_serializing_if = "Option::is_none")
        agent: Option<AskingAgent>,
        /// The named shell the line runs in.
        @serde(default, skip_serializing_if = "Option::is_none")
        shell: Option<AskingShell>,
        /// The view of an MCP server that asks, when one does.
        @serde(default, skip_serializing_if = "Option::is_none")
        view: Option<AskingView>,
    },
    /// The answer to one permission question.
    PermissionResolved("permission.resolved") {
        permission_id: PermissionId,
        answer: PermissionDecision,
        by: ApprovalBy,
        /// Why it was refused, in the words of whoever refused it.
        @serde(default, skip_serializing_if = "Option::is_none")
        reason: Option<String>,
        /// Which bytes of `reason` came from the owner's keyboard, as in `user.message`.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        keyed: Vec<Range<usize>>,
    },
    /// The owner allowed something for the rest of this session.
    PermissionRemembered("permission.remembered") {
        kind: PermissionKind,
        pattern: String,
        @serde(default, skip_serializing_if = "Option::is_none")
        access: Option<PermissionAccess>,
    },
    /// The owner took back what the session remembered.
    PermissionForgotten("permission.forgotten") {
        /// Absent when everything was taken back.
        @serde(default, skip_serializing_if = "Option::is_none")
        kind: Option<PermissionKind>,
        /// Absent when everything was taken back.
        @serde(default, skip_serializing_if = "Option::is_none")
        pattern: Option<String>,
        @serde(default, skip_serializing_if = "Option::is_none")
        access: Option<PermissionAccess>,
    },
    /// The owner chose a permission mode for this session.
    PermissionModeChanged("permission.mode_changed") {
        mode: PermissionMode,
    },
    /// The owner set what this session and its agents may cost in all, in place of the
    /// limit in the config.
    BudgetChanged("budget.changed") {
        /// Millionths of a US dollar. Absent for no limit.
        @serde(default, skip_serializing_if = "Option::is_none")
        cost_micros: Option<u64>,
    },
    /// The owner is asked to grant something the sandbox keeps out of reach.
    GrantRequested("grant.requested") {
        grant_id: GrantId,
        /// The call that asked, when a live model call did.
        @serde(default, skip_serializing_if = "Option::is_none")
        call_id: Option<CallId>,
        request: GrantRequest,
        /// The agent that asks, when it comes from one below the session that
        /// records it.
        @serde(default, skip_serializing_if = "Option::is_none")
        agent: Option<AskingAgent>,
    },
    /// The owner answered a grant request.
    GrantResolved("grant.resolved") {
        grant_id: GrantId,
        decision: GrantDecision,
        by: ApprovalBy,
    },
    /// The owner took back a session grant, or all of them.
    GrantForgotten("grant.forgotten") {
        /// Absent, as `site` is then, when every session grant was taken back.
        @serde(default, skip_serializing_if = "Option::is_none")
        port: Option<u16>,
        @serde(default, skip_serializing_if = "Option::is_none")
        site: Option<String>,
    },
    /// The model asked the owner a question during a bash call.
    QuestionRequested("question.requested") {
        question_id: QuestionId,
        /// The call that asks. For an agent's it is the agent's number and its call, such as
        /// `2/call_7`, which is no call of the session that records it.
        call_id: CallId,
        question: String,
        @serde(default, skip_serializing_if = "Option::is_none")
        title: Option<String>,
        @serde(default, skip_serializing_if = "Vec::is_empty")
        choices: Vec<String>,
        @serde(default)
        multiple: bool,
        /// Whether a free-form answer may be empty or whitespace-only.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        allow_blank: bool,
        /// Whether the owner may answer in their own words instead of with a choice.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        own_words: bool,
        @serde(flatten)
        look: crate::QuestionLook,
        @serde(default, skip_serializing_if = "Option::is_none")
        page: Option<Box<QuestionPage>>,
        /// The questions that are asked together, when it is several.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        steps: Vec<QuestionStep>,
        /// Whether the model works on while it waits. It then outlives its call, its turn,
        /// and the process.
        @serde(default, skip_serializing_if = "std::ops::Not::not")
        later: bool,
        /// The agent that asks, when it comes from one below the session that
        /// records it.
        @serde(default, skip_serializing_if = "Option::is_none")
        agent: Option<AskingAgent>,
    },
    /// The model is told what the owner said to a question that waited while it worked. It
    /// is a message for the model, and never one that the owner typed.
    QuestionAnswered("question.answered") {
        msg_id: MsgId,
        question_id: QuestionId,
        @serde(flatten)
        said: LateAnswer,
    },
    /// The pending question was answered, declined, cancelled, or withdrawn.
    QuestionResolved("question.resolved") {
        question_id: QuestionId,
        outcome: QuestionOutcome,
        /// For one that waited while the model worked: what the model is told with its next
        /// request, in a `question.answered`. A log without that still owes it to the model.
        @serde(default, skip_serializing_if = "Option::is_none")
        said: Option<Box<LateAnswer>>,
    },
    Warning("session.warning") {
        code: String,
        message: String,
        /// How to resolve it. Absent only on a warning written before hints
        /// became required; read such a record as a plain remark.
        @serde(default, skip_serializing_if = "Option::is_none")
        hint: Option<String>,
    },
    /// Something worth noting that needs no action. Not a warning, not part of
    /// the transcript, and it carries no hint.
    Notice("session.notice") {
        kind: NoticeKind,
        message: String,
        /// The ids of the models that `message` names, of the provider that is asked. A
        /// surface can show the names a person knows them by instead.
        @serde(default, skip_serializing_if = "Vec::is_empty")
        models: Vec<String>,
    },
    /// Whether the answer of a run fits the schema the run was given. It is the last
    /// event of the run, and a run without a schema has none.
    RunResult("run.result") {
        @serde(flatten)
        result: AnswerResult,
    },
    /// A run began that goes on whether or not anybody watches it. The session is held
    /// to its terms until the `run.ended` that follows, also when it is opened again
    /// after its process died.
    RunStarted("run.started") {
        @serde(flatten)
        terms: RunTerms,
    },
    /// That run is over, which can be before its session is.
    RunEnded("run.ended") {
        /// Its last turn. Absent when it had none.
        @serde(default, skip_serializing_if = "Option::is_none")
        turn_id: Option<TurnId>,
        reason: TurnReason,
        /// What stopped it, when something did.
        @serde(default, skip_serializing_if = "Option::is_none")
        stopped_by: Option<StoppedBy>,
        /// Whether its answer fits the schema it was given.
        @serde(default, skip_serializing_if = "Option::is_none")
        result: Option<AnswerResult>,
    },
    /// A plugin-authored record, namespaced by the plugin that wrote it. The
    /// data is opaque to the core and must carry metadata only.
    PluginEvent("plugin.event") {
        plugin: String,
        kind: String,
        data: Value,
    },
}

/// The named shell a `bash` call ran in, and what became of its state. Empty for
/// a call that named none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ShellRecord {
    /// Its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// The folder its next command starts in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_cwd: Option<String>,
    /// Why the command's folder and variables were not kept, when they were not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_unsaved: Option<String>,
    /// The shell that was dropped to make room for this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_replaced: Option<String>,
}

impl ShellRecord {
    #[must_use]
    pub fn new(shell: impl Into<String>, cwd: impl Into<String>) -> Self {
        Self {
            shell: Some(shell.into()),
            shell_cwd: Some(cwd.into()),
            shell_unsaved: None,
            shell_replaced: None,
        }
    }

    #[must_use]
    pub fn with_unsaved(mut self, why: Option<String>) -> Self {
        self.shell_unsaved = why;
        self
    }

    #[must_use]
    pub fn with_replaced(mut self, name: Option<String>) -> Self {
        self.shell_replaced = name;
        self
    }

    /// What a result's first line says about the shell, or `None` for a call that
    /// named none. `new` is [`EventPayload::ToolFinished`]'s `shell_reset`.
    #[must_use]
    pub fn header(&self, new: bool) -> Option<String> {
        let mut said = format!("shell={}", self.shell.as_deref()?);
        let notes: Vec<String> = [
            new.then(|| "new".to_owned()),
            self.shell_replaced
                .as_ref()
                .map(|name| format!("replaced {name}")),
            self.shell_unsaved
                .as_ref()
                .map(|why| format!("state not saved: {why}")),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !notes.is_empty() {
            said.push_str(&format!(" ({})", notes.join("; ")));
        }
        if let Some(cwd) = &self.shell_cwd {
            // The header is one line, whatever a folder is called.
            let cwd = display_safe(cwd).replace(char::is_control, "?");
            said.push_str(&format!(" cwd={cwd}"));
        }
        Some(said)
    }
}

/// How a command ended, shared by `tool.finished` and `shell.finished`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ExecOutcome {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// POSIX signal number when the command was killed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub interrupted: bool,
    pub duration_ms: u64,
    pub output_inline: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
    pub output_bytes: u64,
    pub output_lines: u64,
    pub binary: bool,
    /// The background job the command goes on as, when it reached the default time
    /// limit. It has not ended, so it has neither an exit code nor a signal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
}

impl ExecOutcome {
    #[must_use]
    pub fn new(duration_ms: u64, output_inline: impl Into<String>) -> Self {
        Self {
            exit_code: None,
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms,
            output_inline: output_inline.into(),
            output_path: None,
            output_bytes: 0,
            output_lines: 0,
            binary: false,
            job: None,
        }
    }

    #[must_use]
    pub fn with_exit_code(mut self, exit_code: Option<i32>) -> Self {
        self.exit_code = exit_code;
        self
    }

    #[must_use]
    pub fn with_signal(mut self, signal: Option<i32>) -> Self {
        self.signal = signal;
        self
    }

    #[must_use]
    pub fn with_timed_out(mut self, timed_out: bool) -> Self {
        self.timed_out = timed_out;
        self
    }

    #[must_use]
    pub fn with_interrupted(mut self, interrupted: bool) -> Self {
        self.interrupted = interrupted;
        self
    }

    #[must_use]
    pub fn with_output_path(mut self, output_path: Option<String>) -> Self {
        self.output_path = output_path;
        self
    }

    #[must_use]
    pub fn with_output_bytes(mut self, output_bytes: u64) -> Self {
        self.output_bytes = output_bytes;
        self
    }

    #[must_use]
    pub fn with_output_lines(mut self, output_lines: u64) -> Self {
        self.output_lines = output_lines;
        self
    }

    #[must_use]
    pub fn with_binary(mut self, binary: bool) -> Self {
        self.binary = binary;
        self
    }

    #[must_use]
    pub fn with_job(mut self, job: Option<String>) -> Self {
        self.job = job;
        self
    }

    /// Whether this outcome is a tool failure, as a dialect's error flag means.
    /// A clean exit and a command that goes on as a job are the only non-error
    /// outcomes; a signal, timeout, interrupt, or missing exit (a call that never
    /// ran) is an error.
    #[must_use]
    pub fn is_error(&self) -> bool {
        if self.job.is_some() {
            return false;
        }
        self.interrupted || self.timed_out || self.signal.is_some() || self.exit_code != Some(0)
    }
}

fn default_max_depth() -> u8 {
    crate::DEFAULT_MAX_DEPTH
}

/// The spec a child was started with, as recorded in `child.spawned`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ChildSpawnSpec {
    #[serde(default)]
    pub task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_role: Option<crate::ModelRole>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_tools: bool,
    #[serde(default)]
    pub commands: crate::CommandFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default = "default_max_depth")]
    pub max_depth: u8,
    /// Instructions added after the base prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// The skills it has read when it starts, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<crate::ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<crate::AgentDefinition>,
    /// Whether it started with a copy of this session's conversation.
    #[serde(default, skip_serializing_if = "is_false")]
    pub fork: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
    /// Whether nothing held it to `read_only`: the owner allowed that.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unenforced: bool,
    #[serde(default, skip_serializing_if = "crate::SpendLimits::is_empty")]
    pub limits: crate::SpendLimits,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<crate::AgentWorktree>,
    /// How many agents could work at once below the top session, when that is who
    /// started this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_running: Option<usize>,
    /// The step of a workflow that the agent does, as `Test#3`. Its endings go to the run,
    /// also when this process no longer has that run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// The run that the step is of. Absent in a log from before this was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<crate::RunOfWorkflow>,
    /// The program that it is, in place of a session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<crate::ProgramVersion>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl ChildSpawnSpec {
    #[must_use]
    pub fn new(task: impl Into<String>) -> Self {
        Self {
            task: task.into(),
            system_prompt: None,
            model: None,
            model_role: None,
            no_tools: false,
            commands: crate::CommandFilter::All,
            granted: None,
            cwd: None,
            max_depth: crate::DEFAULT_MAX_DEPTH,
            instructions: None,
            skills: Vec::new(),
            effort: None,
            definition: None,
            fork: false,
            read_only: false,
            unenforced: false,
            limits: crate::SpendLimits::default(),
            worktree: None,
            step: None,
            workflow: None,
            max_running: None,
            program: None,
        }
    }

    #[must_use]
    pub fn with_granted(mut self, granted: Vec<String>) -> Self {
        self.granted = Some(granted);
        self
    }

    #[must_use]
    pub fn with_system_prompt(mut self, system_prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(system_prompt.into());
        self
    }

    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    #[must_use]
    pub fn with_model_role(mut self, model_role: crate::ModelRole) -> Self {
        self.model_role = Some(model_role);
        self
    }

    #[must_use]
    pub fn without_tools(mut self) -> Self {
        self.no_tools = true;
        self
    }

    #[must_use]
    pub fn with_commands(mut self, commands: crate::CommandFilter) -> Self {
        self.commands = commands;
        self
    }

    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<String>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    #[must_use]
    pub fn with_max_depth(mut self, max_depth: u8) -> Self {
        self.max_depth = max_depth;
        self
    }

    #[must_use]
    pub fn no_tools(&self) -> bool {
        self.no_tools
    }
}

/// One fragment of a streamed tool call. Providers send the name and arguments
/// as deltas, so every field but the index is optional.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ToolCallDelta {
    pub index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<CallId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
}

impl ToolCallDelta {
    #[must_use]
    pub fn new(
        index: u32,
        id: Option<CallId>,
        name: Option<String>,
        arguments: Option<String>,
    ) -> Self {
        Self {
            index,
            id,
            name,
            arguments,
        }
    }
}

#[cfg(test)]
mod tests;
