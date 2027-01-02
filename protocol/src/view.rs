//! The conversation of a session as a person reads it: finished blocks, made from the events
//! of its log.
//!
//! A block says what it is and carries no layout. It is replaced whole when it changes, and
//! what is being written comes in pieces ([`ViewItem::Text`]) until then. A block is the same
//! whether it was made while the session worked, after a resume, or from a stored log.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

pub use crate::NamedFile;
use crate::connection::McpViewFacts;
use crate::warning::Warning;
use crate::{
    AgentState, ApprovalBy, ApprovalDecision, ApprovalId, AskingAgent, AskingShell, AskingView,
    BlobRef, CallId, CommandFacts, ContentPart, ErrorKind, Escalation, GrantDecision, GrantId,
    GrantRequest, HookPoint, MsgId, PermissionDecision, PermissionId, PermissionItem, QuestionId,
    QuestionLook, QuestionOutcome, QuestionPage, QuestionStep, QueueId, QueuedInput, SessionId,
    StoppedBy, TurnId, TurnReason, UnsentInput, UserPicture,
};
use crate::{MemoryCounts, MemoryTouch, PlanFacts, PlanNote};

/// How many blocks a page has when nobody says.
pub const VIEW_LIMIT: usize = 200;

/// How many places the blocks of one event can take. [`Block::order`] is made from both.
const PLACES: u64 = 4096;

/// Which block it is: the `seq` of the event that starts it, and its place among the blocks
/// that this event starts. It is written as `<seq>.<place>`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId {
    order: u64,
}

impl BlockId {
    /// The block at `place` of those that the event `seq` starts. Every place past the last
    /// one there is room for is that last one.
    #[must_use]
    pub fn new(seq: u64, place: u64) -> Self {
        Self {
            order: seq * PLACES + place.min(PLACES - 1),
        }
    }

    /// The block that stands at `order`.
    #[must_use]
    pub fn at(order: u64) -> Self {
        Self { order }
    }

    /// Where it stands among all blocks of the session.
    #[must_use]
    pub fn order(self) -> u64 {
        self.order
    }

    /// The event that starts it.
    #[must_use]
    pub fn seq(self) -> u64 {
        self.order / PLACES
    }

    /// Its place among the blocks of that event.
    #[must_use]
    pub fn place(self) -> u64 {
        self.order % PLACES
    }
}

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.seq(), self.place())
    }
}

/// A text that names no block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NoBlockId;

impl fmt::Display for NoBlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a block is named as its event and its place, such as 12.0")
    }
}

impl std::error::Error for NoBlockId {}

impl FromStr for BlockId {
    type Err = NoBlockId;

    /// The `seq` of an event alone names the first block of it.
    fn from_str(text: &str) -> Result<Self, NoBlockId> {
        let (seq, place) = text.split_once('.').unwrap_or((text, "0"));
        let (Ok(seq), Ok(place)) = (seq.parse::<u64>(), place.parse::<u64>()) else {
            return Err(NoBlockId);
        };
        if place >= PLACES || seq >= u64::MAX / PLACES {
            return Err(NoBlockId);
        }
        Ok(Self::new(seq, place))
    }
}

impl Serialize for BlockId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for BlockId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for BlockId {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "BlockId".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "Which block it is: the seq of the event that starts it and its place, as <seq>.<place>",
        })
    }
}

/// One thing in the conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Block {
    pub id: BlockId,
    /// Where it stands. It never changes, and numbers can have gaps.
    pub order: u64,
    /// The turn it is part of. Absent for what happened between turns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnId>,
    /// When it began, as the log has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub state: BlockState,
    /// The events of the log that it was made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<Seqs>,
    /// A plain line that says what it is, for a surface that does not know its kind.
    pub text: String,
    /// Whether it may be folded together with its neighbors that say so too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folds: bool,
    /// What it adds to the line that stands for folded blocks.
    #[serde(default, skip_serializing_if = "Counts::is_empty")]
    pub counts: Counts,
    #[serde(flatten)]
    pub kind: BlockKind,
}

impl Block {
    /// The block `id`, which is done and says only what it is.
    #[must_use]
    pub fn new(id: BlockId, kind: BlockKind, text: impl Into<String>) -> Self {
        Self {
            id,
            order: id.order(),
            turn: None,
            at: None,
            state: BlockState::Done,
            seq: None,
            text: text.into(),
            folds: false,
            counts: Counts::default(),
            kind,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BlockState {
    /// It is being written, runs, or waits for an answer.
    Live,
    Done,
}

/// The first and the last event that a block was made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Seqs {
    pub first: u64,
    pub last: u64,
}

impl Seqs {
    #[must_use]
    pub fn new(first: u64, last: u64) -> Self {
        Self { first, last }
    }
}

/// What a block adds to the line that stands for folded blocks. What is left out is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
#[non_exhaustive]
pub struct Counts {
    /// Time spent thinking.
    #[serde(skip_serializing_if = "is_zero")]
    pub thought_ms: u64,
    /// Commands that none of the others count.
    #[serde(skip_serializing_if = "is_zero")]
    pub commands: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub skills: u64,
    /// What became of memories.
    #[serde(skip_serializing_if = "MemoryCounts::is_empty")]
    pub memories: MemoryCounts,
    /// Questions that a command asked the owner.
    #[serde(skip_serializing_if = "is_zero")]
    pub questions: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub jobs: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub mcp_calls: u64,
    /// Web pages that were read with `fetch`.
    #[serde(skip_serializing_if = "is_zero")]
    pub web_pages: u64,
    /// Steps in the browser of the app that none of the next two count.
    #[serde(skip_serializing_if = "is_zero")]
    pub browser: u64,
    /// Pictures of a page in the browser, which the model took to look at.
    #[serde(skip_serializing_if = "is_zero")]
    pub pictures: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub downloads: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub agents_started: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub agents_finished: u64,
}

impl Counts {
    /// Whether it adds nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

fn is_zero(count: &u64) -> bool {
    *count == 0
}

/// What a block is, and what it holds for that.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BlockKind {
    /// What the owner sent.
    User(UserBlock),
    /// What came from somewhere else, such as an issue. It is not the owner speaking.
    Outside(OutsideBlock),
    /// A skill that the model loaded.
    Skill(SkillBlock),
    Reply(ReplyBlock),
    Thought(ThoughtBlock),
    /// A command that the model ran.
    Command(CommandBlock),
    /// A command that the owner ran with `!`.
    Shell(CommandBlock),
    /// Pictures that the model showed the owner.
    Pictures(PicturesBlock),
    /// What an agent answered.
    Agent(AgentBlock),
    /// What a hook had the model read.
    Hook(HookBlock),
    Question(Box<QuestionBlock>),
    /// What the owner answered to a question that waited while the model worked.
    Answer(AnswerBlock),
    Permission(PermissionBlock),
    /// A question about a command that the sandbox stopped.
    Sandbox(SandboxBlock),
    /// A question whether a job may listen on a port of this computer.
    Grant(GrantBlock),
    Note(NoteBlock),
    Warning(WarningBlock),
    Failure(FailureBlock),
    TurnEnd(TurnEndBlock),
    /// A kind that this build does not know. [`Block::text`] says what it is.
    #[serde(other)]
    Unknown,
}

/// The message of a [`BlockKind::User`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct UserBlock {
    /// Absent for a slash command that sent the model no message, such as `/critic`.
    pub msg_id: Option<MsgId>,
    /// What they wrote, without what the session added to it.
    pub message: String,
    /// The files that the message names, in the order it names them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<NamedFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachedFile>,
    /// The skills that it loaded, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    /// The agents that it names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    /// Whether a turn that was running already read it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub steered: bool,
    /// What it was called while it waited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_id: Option<QueueId>,
    /// What the slash command began that the message starts with, as it stands now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<CommandFacts>,
    /// What the owner typed after `/handoff`, in the message that it wrote for them. It is empty
    /// when they typed nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed_off: Option<String>,
}

/// A file that was sent with a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AttachedFile {
    pub media_type: String,
    /// Where its bytes are kept.
    pub blob: BlobRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl AttachedFile {
    /// The file that `part` of a message is. Text is none.
    #[must_use]
    pub fn of(part: &ContentPart) -> Option<Self> {
        let (media_type, blob, name) = match part {
            ContentPart::Text { .. } => return None,
            ContentPart::Image {
                media_type,
                blob,
                name,
            } => (media_type, blob, name.clone()),
            ContentPart::Document {
                media_type,
                blob,
                name,
            }
            | ContentPart::Audio {
                media_type,
                blob,
                name,
            } => (media_type, blob, Some(name.clone())),
        };
        Some(Self {
            media_type: media_type.clone(),
            blob: blob.clone(),
            name,
        })
    }
}

/// The text of a [`BlockKind::Outside`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OutsideBlock {
    pub msg_id: Option<MsgId>,
    /// Where it came from, as whoever sent it says.
    pub from: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachedFile>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub steered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_id: Option<QueueId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SkillBlock {
    pub name: String,
}

/// The words of a [`BlockKind::Reply`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReplyBlock {
    pub markdown: String,
    /// How it ended when that was not the ordinary way: `interrupted`, or what the provider
    /// says, such as `length`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ThoughtBlock {
    pub markdown: String,
    /// How long the model thought. Of several thoughts in one reply, the first has the time
    /// of all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
}

/// A [`BlockKind::Command`] or a [`BlockKind::Shell`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CommandBlock {
    /// Its call, once the model has named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<CallId>,
    /// What the model says that it is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub command: String,
    /// The folder it leaves its shell in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// The named shell it runs in, when that is not the usual one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    pub ran: CommandState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<CommandOutput>,
    /// The background job that it goes on as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// Why it did not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Problem>,
    /// The first of the Servo commands that it ran, such as those of an MCP server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servo: Vec<ServoCommand>,
    /// What it did to memories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memories: Vec<MemoryTouch>,
    /// The pictures that it handed to the model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<AttachedFile>,
}

/// How far a command is, or how it ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CommandState {
    /// The model is still writing it.
    #[default]
    Writing,
    /// It waits for a command before it, or for whoever decides whether it may run.
    Waiting,
    Running,
    Ok,
    Failed,
    /// It was interrupted.
    Stopped,
    /// A person, an entry of the config, or a plugin did not let it run.
    Refused,
    /// It goes on as a background job.
    Job,
}

/// What a command printed: all of it, or its first and last part.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CommandOutput {
    /// How it began. Absent when `end` has all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// The end of it, or all.
    pub end: String,
    /// Whether anything is missing between the two, or before `end`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    pub bytes: u64,
    /// How many lines it has, once it is complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
    /// The event to give `output.read`, which has all of it. Absent while the command runs,
    /// and when none of it was left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<u64>,
}

/// What went wrong, and what to do about it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Problem {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl Problem {
    #[must_use]
    pub fn new(message: impl Into<String>, hint: Option<String>) -> Self {
        Self {
            message: message.into(),
            hint,
        }
    }
}

/// A command that Servo itself has, which a command of the model ran.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ServoCommand {
    /// Its name, such as `job`. That of an MCP server starts with `mcp-`.
    pub name: String,
    /// Its first word, such as `start`, or the tool of the MCP server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

impl ServoCommand {
    #[must_use]
    pub fn new(name: impl Into<String>, action: Option<String>) -> Self {
        Self {
            name: name.into(),
            action,
        }
    }
}

/// The answer of a [`BlockKind::Agent`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AgentBlock {
    /// Its number, such as `2`.
    pub agent: String,
    /// What it is called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Its session. Absent for one that failed before it had any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// How it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<AgentState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_ms: Option<u64>,
    pub markdown: String,
}

/// The pictures of a [`BlockKind::Pictures`], which stand side by side. [`Block::text`] has
/// their names.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PicturesBlock {
    pub pictures: Vec<UserPicture>,
    /// They are a before and an after with the same proportions, to lay over each other.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compare: bool,
}

/// The text of a [`BlockKind::Hook`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct HookBlock {
    /// What a person knows it by, such as the name of its script.
    pub name: String,
    /// The point it ran at. At `pre_turn_end`, it kept the turn going.
    pub point: HookPoint,
    pub message: String,
}

impl HookBlock {
    #[must_use]
    pub fn new(name: impl Into<String>, point: HookPoint, message: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            point,
            message: message.into(),
        }
    }
}

/// The answer of a [`BlockKind::Answer`], where the model reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AnswerBlock {
    pub msg_id: MsgId,
    pub question_id: QuestionId,
    /// What the question is called: its title, or how it begins.
    pub name: String,
    pub answer: String,
}

impl AnswerBlock {
    #[must_use]
    pub fn new(
        msg_id: MsgId,
        question_id: QuestionId,
        name: impl Into<String>,
        answer: impl Into<String>,
    ) -> Self {
        Self {
            msg_id,
            question_id,
            name: name.into(),
            answer: answer.into(),
        }
    }
}

/// What a [`BlockKind::Question`] asks the owner. The log has what they answered only for one
/// that waited while the model worked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct QuestionBlock {
    pub question_id: QuestionId,
    pub call_id: CallId,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multiple: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_blank: bool,
    /// Whether the owner may answer in their own words instead of with a choice.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_words: bool,
    #[serde(flatten)]
    pub look: QuestionLook,
    /// What has to be read before it can be answered. The last of `choices` then changes
    /// nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<QuestionPage>,
    /// The questions that are asked together, when it is several.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<QuestionStep>,
    /// Whether the model works on while it waits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub later: bool,
    /// The agent that asks, when it is not the session itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AskingAgent>,
    /// Absent while it waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<QuestionOutcome>,
}

impl QuestionBlock {
    /// A question that call `call_id` asks and nobody has answered.
    #[must_use]
    pub fn new(question_id: QuestionId, call_id: CallId, question: impl Into<String>) -> Self {
        Self {
            question_id,
            call_id,
            question: question.into(),
            title: None,
            choices: Vec::new(),
            multiple: false,
            allow_blank: false,
            own_words: false,
            look: QuestionLook::default(),
            page: None,
            steps: Vec::new(),
            later: false,
            agent: None,
            outcome: None,
        }
    }
}

/// The line that a [`BlockKind::Permission`] asks about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PermissionBlock {
    pub permission_id: PermissionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<CallId>,
    pub line: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<PermissionItem>,
    /// Why the line could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreadable: Option<String>,
    /// Whether it asks to run the whole command again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rerun: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AskingAgent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<AskingShell>,
    /// The view of an MCP server that asks, when one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<AskingView>,
    /// Absent while it waits, and when it was dropped with its turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<PermissionDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<ApprovalBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl PermissionBlock {
    /// A question about `line` that nobody has answered.
    #[must_use]
    pub fn new(permission_id: PermissionId, line: impl Into<String>) -> Self {
        Self {
            permission_id,
            call_id: None,
            line: line.into(),
            items: Vec::new(),
            unreadable: None,
            rerun: false,
            agent: None,
            shell: None,
            view: None,
            answer: None,
            by: None,
            reason: None,
        }
    }
}

/// What a [`BlockKind::Sandbox`] asks about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SandboxBlock {
    pub approval_id: ApprovalId,
    pub call_id: CallId,
    pub detail: Escalation,
    /// Absent while it waits, and when it was dropped with its turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<ApprovalDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<ApprovalBy>,
}

impl SandboxBlock {
    /// A question about `detail` that nobody has answered.
    #[must_use]
    pub fn new(approval_id: ApprovalId, call_id: CallId, detail: Escalation) -> Self {
        Self {
            approval_id,
            call_id,
            detail,
            answer: None,
            by: None,
        }
    }
}

/// What a [`BlockKind::Grant`] asks for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GrantBlock {
    pub grant_id: GrantId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<CallId>,
    pub request: GrantRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AskingAgent>,
    /// Absent while it waits, and when it was dropped with its turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<GrantDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<ApprovalBy>,
}

impl GrantBlock {
    /// A question about `request` that nobody has answered.
    #[must_use]
    pub fn new(grant_id: GrantId, request: GrantRequest) -> Self {
        Self {
            grant_id,
            call_id: None,
            request,
            agent: None,
            answer: None,
            by: None,
        }
    }
}

/// A line about the session itself, which [`Block::text`] has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NoteBlock {
    pub about: NoteAbout,
    /// The models that the line names, as `provider/model`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    /// The run of a workflow that the line is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<WorkflowNote>,
    /// What became of a plan, when the line says that. What it is called and what there is to
    /// say about it stand apart by two spaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanNote>,
    /// What had the session go on by itself, or what it was told of while it worked, when the
    /// line says that: the `kind` of the
    /// [`WakeTrigger`](crate::protocol::WakeTrigger), or the id of the plugin that did it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub woken_by: Option<String>,
    /// The canvas that was shown, when the line says that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas: Option<CanvasNote>,
    /// The view of an MCP server that came with a call, when the line stands for that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_view: Option<McpViewFacts>,
    /// The pull request that was opened, when the line says that and auto-merge could look
    /// after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull: Option<PullNote>,
}

/// Which pull request of the session a [`NoteBlock`] offers to auto-merge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullNote {
    pub number: u64,
}

impl PullNote {
    /// What the plugin that looks after pull requests records when it offers one.
    pub const PLUGIN: &str = "auto_merge";
    pub const KIND: &str = "auto_merge.offered";

    #[must_use]
    pub const fn new(number: u64) -> Self {
        Self { number }
    }

    /// Read it from a `plugin.event`, and `None` from any other.
    #[must_use]
    pub fn read(plugin: &str, kind: &str, data: &serde_json::Value) -> Option<Self> {
        let is_one = plugin == Self::PLUGIN && kind == Self::KIND;
        is_one.then(|| Self::deserialize(data).ok())?
    }

    /// The line for a surface where commands are typed.
    #[must_use]
    pub fn text(self) -> String {
        let Self { number } = self;
        format!("Opened #{number}. To have Servo take it to the merge, run /auto-merge {number}")
    }
}

/// Which canvas a [`NoteBlock`] is about, and how often its page had been replaced then.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CanvasNote {
    pub name: String,
    pub title: String,
    pub version: u64,
}

impl CanvasNote {
    /// What the plugin that keeps canvases records when one is shown.
    pub const PLUGIN: &str = "canvas";
    pub const KIND: &str = "shown";

    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>, version: u64) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            version,
        }
    }

    /// Read it from a `plugin.event`, and `None` from any other.
    #[must_use]
    pub fn read(plugin: &str, kind: &str, data: &serde_json::Value) -> Option<Self> {
        let is_one = plugin == Self::PLUGIN && kind == Self::KIND;
        is_one.then(|| Self::deserialize(data).ok())?
    }
}

/// What the plugin that connects MCP servers records about their views.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum McpViewNews {
    /// A tool was called, and this is what it shows.
    Shown(McpViewFacts),
    /// The view had a tool called that can change something.
    Called {
        title: String,
        server: String,
        tool: String,
        /// Why it came to nothing, when it did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        problem: Option<String>,
    },
}

impl McpViewNews {
    pub const PLUGIN: &str = "mcp";
    pub const KIND: &str = "view";

    /// Read it from a `plugin.event`, and `None` from any other.
    #[must_use]
    pub fn read(plugin: &str, kind: &str, data: &serde_json::Value) -> Option<Self> {
        let is_one = plugin == Self::PLUGIN && kind == Self::KIND;
        is_one.then(|| Self::deserialize(data).ok())?
    }
}

impl NoteBlock {
    #[must_use]
    pub fn new(about: NoteAbout) -> Self {
        Self {
            about,
            models: Vec::new(),
            workflow: None,
            plan: None,
            woken_by: None,
            canvas: None,
            mcp_view: None,
            pull: None,
        }
    }

    #[must_use]
    pub fn with_workflow(mut self, workflow: WorkflowNote) -> Self {
        self.workflow = Some(workflow);
        self
    }

    with_fields!(
        with_plan => plan: Option<PlanNote>,
        with_woken_by => woken_by: Option<String>,
        with_canvas => canvas: Option<CanvasNote>,
        with_mcp_view => mcp_view: Option<McpViewFacts>,
        with_pull => pull: Option<PullNote>,
    );
}

/// What a line of a [`NoteBlock`] about a workflow says, besides its text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkflowNote {
    /// Its name as the text has it, such as `Review Change`.
    pub name: String,
    /// The number of the run in its session. Absent before it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<u32>,
    /// Whether the run began here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_start: bool,
    /// Whether something went wrong.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_wrong: bool,
}

impl WorkflowNote {
    #[must_use]
    pub fn new(name: impl Into<String>, run: Option<u32>) -> Self {
        Self {
            name: name.into(),
            run,
            is_start: false,
            is_wrong: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NoteAbout {
    Model,
    Effort,
    Mode,
    /// What the session may cost.
    Budget,
    Name,
    Compaction,
    /// The session started to work by itself, such as after a job ended.
    Wake,
    /// A plan of the model's.
    Plan,
    /// Something that the owner allowed.
    Permission,
    /// The goal that the session works on.
    Goal,
    /// Work in the background, such as a job that ended while the model worked.
    Job,
    /// Another session, such as one that was started from here or that asked something.
    Session,
    /// Anything else, and what this build does not know.
    #[default]
    #[serde(other)]
    Other,
}

/// What to do about the warning that [`Block::text`] has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WarningBlock {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// What to do about the failure that [`Block::text`] has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FailureBlock {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// What went wrong with the model, in the words of `error_kind` in `model.error`:
    /// `invalid_key`, `quota`, `rate_limit`, `overloaded`, `connect`, `context_length`,
    /// `no_model`, and others. Absent when it was not the model that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<ErrorKind>,
    /// The provider and the model that it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Whether the same message can go through when it is sent again as it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retryable: bool,
}

/// How a turn ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TurnEndBlock {
    pub reason: TurnReason,
    /// The plugin that ended it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<StoppedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_ms: Option<u64>,
    /// The tokens of all its requests together.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub input_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub output_tokens: u64,
    /// The messages that it read. What they cost is in the session's spending.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<MsgId>,
}

impl TurnEndBlock {
    #[must_use]
    pub fn new(reason: TurnReason) -> Self {
        Self {
            reason,
            stopped_by: None,
            took_ms: None,
            input_tokens: 0,
            output_tokens: 0,
            messages: Vec::new(),
        }
    }
}

/// The part of a block that something is added to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BlockPart {
    /// `markdown` of a reply or a thought.
    Markdown,
    /// `command` of a command.
    Command,
    /// `output.end` of a command, which [`CommandOutput::bytes`] counts too.
    Output,
}

/// Blocks that follow each other, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BlockPage {
    pub blocks: Vec<Block>,
    /// Whether there are blocks before these.
    #[serde(default)]
    pub older: bool,
    /// Whether there are blocks after these.
    #[serde(default)]
    pub newer: bool,
    /// Blocks before these that still wait for the owner, oldest first. Only the newest page
    /// has them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<Block>,
    /// How the plan of the session stands, when it has one that is open. Only the newest page
    /// has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Box<PlanFacts>>,
}

impl BlockPage {
    #[must_use]
    pub fn new(blocks: Vec<Block>, older: bool, newer: bool) -> Self {
        Self {
            blocks,
            older,
            newer,
            waiting: Vec::new(),
            plan: None,
        }
    }

    #[must_use]
    pub fn with_waiting(mut self, waiting: Vec<Block>) -> Self {
        self.waiting = waiting;
        self
    }

    with_fields!(with_plan => plan: Option<Box<PlanFacts>>);
}

/// Which blocks to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BlocksFrom {
    Newest,
    /// Those just before this one.
    Before(BlockId),
    /// Those just after this one.
    After(BlockId),
    /// This one with those on both sides of it.
    Around(BlockId),
}

/// Which blocks to read, as it is asked for: the newest, or those beside the one block that is
/// named.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadBlocks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<BlockId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<BlockId>,
    /// The `seq` of an event will do here as well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub around: Option<BlockId>,
    /// About how many, or [`VIEW_LIMIT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl ReadBlocks {
    /// The blocks that `from` names.
    #[must_use]
    pub fn new(from: BlocksFrom) -> Self {
        let mut read = Self::default();
        match from {
            BlocksFrom::Newest => {}
            BlocksFrom::Before(id) => read.before = Some(id),
            BlocksFrom::After(id) => read.after = Some(id),
            BlocksFrom::Around(id) => read.around = Some(id),
        }
        read
    }

    #[must_use]
    pub fn with_limit(mut self, limit: Option<usize>) -> Self {
        self.limit = limit;
        self
    }

    /// Which blocks they are. Naming more than one block is refused.
    pub fn from(&self) -> crate::Result<BlocksFrom> {
        match (self.before, self.after, self.around) {
            (None, None, None) => Ok(BlocksFrom::Newest),
            (Some(id), None, None) => Ok(BlocksFrom::Before(id)),
            (None, Some(id), None) => Ok(BlocksFrom::After(id)),
            (None, None, Some(id)) => Ok(BlocksFrom::Around(id)),
            _ => Err(crate::Error::Invalid(
                "name one block to read before, after, or around".to_owned(),
            )),
        }
    }
}

/// The conversation at one moment.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ViewMoment {
    /// The newest blocks.
    #[serde(flatten)]
    pub page: BlockPage,
    #[serde(flatten)]
    pub queue: ViewQueue,
    /// The `seq` of the last event in the log.
    pub position: u64,
    /// What there was to say of how the session started, for a client that did not see it start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
}

impl ViewMoment {
    #[must_use]
    pub fn new(page: BlockPage, queue: ViewQueue, position: u64) -> Self {
        Self {
            page,
            queue,
            position,
            warnings: Vec::new(),
        }
    }

    with_fields!(with_warnings => warnings: Vec<Warning>);
}

/// The messages that wait. None of them is a block until a turn reads it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ViewQueue {
    #[serde(default)]
    pub queue: Vec<QueuedInput>,
    /// Those that wait for a person to send them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsent: Vec<UnsentInput>,
    /// Those that were taken back or dropped since the last time this was told, so that no
    /// turn will read them. A reader that fell behind may not be told of one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withdrawn: Vec<QueueId>,
}

impl ViewQueue {
    #[must_use]
    pub fn new(queue: Vec<QueuedInput>, unsent: Vec<UnsentInput>) -> Self {
        Self {
            queue,
            unsent,
            withdrawn: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_withdrawn(mut self, withdrawn: Vec<QueueId>) -> Self {
        self.withdrawn = withdrawn;
        self
    }
}

/// More of a block that is still being written: `add` goes at the end of `part`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ViewText {
    pub id: BlockId,
    pub part: BlockPart,
    pub add: String,
}

impl ViewText {
    #[must_use]
    pub fn new(id: BlockId, part: BlockPart, add: impl Into<String>) -> Self {
        Self {
            id,
            part,
            add: add.into(),
        }
    }
}

/// A block is not part of the conversation after all, such as a reply that is asked for
/// again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ViewRemoved {
    pub id: BlockId,
}

impl ViewRemoved {
    #[must_use]
    pub fn new(id: BlockId) -> Self {
        Self { id }
    }
}

/// What changes in a conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ViewChange {
    /// This block is new, or takes the place of the one with its ID.
    Block(Box<Block>),
    Text(ViewText),
    Removed(ViewRemoved),
    /// The messages that wait are these now.
    Queue(ViewQueue),
    /// The plan of the session stands like this now, which can be that it is over.
    Plan(Box<PlanFacts>),
}

#[cfg(test)]
mod tests;
