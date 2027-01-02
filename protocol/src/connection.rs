//! The session connection: how a surface in another process drives a session.
//!
//! Schema: `spec/tech/protocols.md#session-connection`. The messages are JSON-RPC
//! 2.0, one per line, over a Unix socket the session's host owns. Both sides call
//! the other: a surface calls [`SendInput`] or [`Answer`], and the host calls
//! [`AskParams`] when a slash command has a question for the person who typed it.
//!
//! The parameters of a call are a type that implements [`Call`], which names the
//! method and the type of the answer, so neither side can pair them wrongly. What
//! is only told, and never answered, implements [`Tell`].
//!
//! [`Hello`] and [`Stop`] never change: whatever else two versions disagree about,
//! any client can say what a host is and end it.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::Excerpt;
use crate::agents::{AgentInfo, AgentLoad, AgentSent};
use crate::attention::Standing;
use crate::auto_merge::{
    AutoMergeStarted, AutoMergeStatus, ContinueAutoMerge, MergePull, OpenOwnPull, ReadAutoMerge,
    SetAutoMerge, StartAutoMerge, StopAutoMerge,
};
use crate::browser::{Browser, Sheet};
use crate::changes::{ChangeSet, ChangeSide, ChangeView, FileDiff};
use crate::diagram::Diagram;
use crate::error::ErrorEnvelope;
use crate::frontend::{
    CommandActivity, CommandDoc, Completions, Page, PageContent, PagePart, PromptAdornmentSlot,
    PromptAdornmentSpan, SwitchTo, Switched, Waiting,
};
use crate::inputs::{FilledInputs, InputForm};
use crate::jobs::{JobList, JobLog, ReadJobLog, ReadJobs, StopJob};
use crate::offers::{ModelOffers, ModelPick};
use crate::page_actions::{PageAct, PageAnswer, PageQuestion};
use crate::permissions::{GlobCheck, PermissionAnswer, PermissionCheck, PermissionReport};
use crate::presentation::Presentation;
use crate::sandbox::SandboxPosture;
use crate::spending::{SpendingReport, SpendingTotals};
use crate::view::{
    Block, BlockPage, ReadBlocks, ViewChange, ViewMoment, ViewQueue, ViewRemoved, ViewText,
};
use crate::warning::Warning;
use crate::workflow_runs::{
    ReadWorkflowRun, ReadWorkflowStep, RepairWorkflowStep, ResumeWorkflow, SaveWorkflow,
    SavedWorkflow, StopWorkflow, WorkflowLook, WorkflowStepDetail,
};
use crate::{
    ApprovalDecision, ApprovalId, AskParams, AskResult, BlobRef, CacheTtl, CallId, ContextUse,
    EmptyResult, FinishReason, ForkTake, ModelRef, NoticeKind, OutsideText, PermissionId,
    PermissionMode, PermissionVerdict, PickParams, PickResult, PlanFacts, QuestionId,
    QuestionReply, QuestionReview, QueueId, RunTerms, RunningWorkflow, SessionId, ShownWidget,
    StoppedBy, SubmitParams, TurnId, TurnReason, Usage, WarnParams, WidgetAnswer, WidgetPage,
    id_type,
};
use crate::{
    ApprovalReport, ConfigApplied, HistoryPage, Moment, PromptReport, ReasoningInfo, ReloadReport,
    StreamItem, TurnOutcome,
};

mod browser;
mod canvas;
mod commands;
mod mcp_view;
mod surface_env;

pub use browser::{
    AskForBrowser, BrowserAllowed, BrowserDone, CancelBrowser, OfferBrowser, RunBrowser,
};
pub use canvas::{
    AllowCanvasSite, CallCanvas, CanvasCalled, CanvasData, CanvasDrawn, CanvasFacts, CanvasKind,
    CanvasPage, CanvasSeen, Canvases, CloseCanvas, DrawCanvas, KeepDrawing, KeepForCanvas,
    ListCanvases, LookAtCanvas, OfferCanvases, OpenCanvas, ReadCanvas, SetCanvasIcon,
};
pub use commands::{
    CancelCommand, CommandDone, HookAnswer, HookAt, OfferCommands, RunCommand, RunHook,
};
pub use mcp_view::{
    AllowMcpViewSites, CallFromMcpView, ListMcpViews, McpViewAnswered, McpViewFacts, McpViewPage,
    McpViewSites, McpViews, PinMcpView, ReadForMcpView, ReadMcpView,
};
pub use surface_env::SurfaceEnv;

/// The version of this protocol. It moves only when two sides that disagree could
/// not work together: a new method or field does not move it. A new value of an enum does,
/// unless its type has a variant for what it does not know, since the other side would
/// drop the whole message it is in.
pub const PROTOCOL: u32 = 10;

/// The most one line may hold, in bytes. A longer one ends the connection.
pub const LINE_LIMIT: usize = 1024 * 1024;

/// The most of a message that travels in one line. A longer message is sent as
/// [`Piece`]s, and escaping can at worst double one, which keeps it under
/// [`LINE_LIMIT`].
pub const PIECE_SIZE: usize = 256 * 1024;

/// The line was not JSON.
pub const PARSE_ERROR: i32 = -32700;
/// The message was not a call this protocol defines the shape of.
pub const INVALID_REQUEST: i32 = -32600;
/// There is no such method.
pub const UNKNOWN_METHOD: i32 = -32601;
/// The method has no such parameters.
pub const INVALID_PARAMS: i32 = -32602;
/// The client has not said hello, or speaks another [`PROTOCOL`].
pub const NOT_GREETED: i32 = -32010;

/// The parameters of a method that is answered.
pub trait Call: Serialize + DeserializeOwned + Send + 'static {
    /// The method's name on the wire.
    const METHOD: &'static str;
    /// What a successful answer holds.
    type Reply: Serialize + DeserializeOwned + Send + 'static;
    /// Whether a key can be in what it is given. What could not be read of it is not said then,
    /// since that can be the key.
    const HOLDS_A_KEY: bool = false;
    /// What both ends go by for a call to a host. It is said in the row of the method.
    const FACTS: CallFacts = CallFacts::NONE;
}

/// What the two ends go by for one call to a host, beside its name and its answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CallFacts {
    /// It gives the session something to do, or changes it. On a session that moved it is
    /// done to the one that took its place.
    pub changes: bool,
    /// Its answer keeps its place among the events and the state around it, because the call
    /// changes what they say. Any other answer goes ahead of what is long.
    pub in_place: bool,
    /// What it goes ahead of on its way to the host.
    pub passes: Passes,
}

/// What a call goes ahead of among those that its client sent before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Passes {
    #[default]
    Nothing,
    /// A file that is still going out, and nothing that is short.
    Long,
    Everything,
}

impl CallFacts {
    const NONE: Self = Self {
        changes: false,
        in_place: false,
        passes: Passes::Nothing,
    };

    const fn changes(mut self) -> Self {
        self.changes = true;
        self
    }

    const fn in_place(mut self) -> Self {
        self.in_place = true;
        self
    }

    const fn passes_long(mut self) -> Self {
        self.passes = Passes::Long;
        self
    }

    const fn passes_everything(mut self) -> Self {
        self.passes = Passes::Everything;
        self
    }

    /// Those of the call `method`, or none for a method that is not known.
    #[must_use]
    pub fn of(method: &str) -> Self {
        let row = CALLS.iter().find(|(name, _)| *name == method);
        row.map_or(Self::NONE, |(_, facts)| *facts)
    }
}

/// The parameters of a notification, which is not answered.
pub trait Tell: Serialize + DeserializeOwned + Send + 'static {
    /// The method's name on the wire.
    const METHOD: &'static str;
}

macro_rules! methods {
    (
        calls { $($params:ty => $method:literal -> $reply:ty $([$($fact:ident)+])?,)+ }
        asks { $($asked:ty => $question:literal -> $answer:ty,)+ }
        tells { $($told:ty => $name:literal,)+ }
        agents {
            calls { $($about:ty => $same:literal -> $other:ty,)+ }
            tells { $($of:ty => $called:literal,)+ }
        }
    ) => {
        $(impl Call for $params {
            const METHOD: &'static str = $method;
            type Reply = $reply;
            const FACTS: CallFacts = CallFacts::NONE$($(.$fact())+)?;
        })+
        /// Every call to a host.
        pub const CALLS: &[(&str, CallFacts)] =
            &[$(($method, <$params as Call>::FACTS),)+];
        /// Those that can be about an agent.
        pub const AGENT_CALLS: &[&str] = &[$($same,)+];
        $(impl Call for $asked {
            const METHOD: &'static str = $question;
            type Reply = $answer;
        })+
        $(impl Tell for $told {
            const METHOD: &'static str = $name;
        })+
        $(impl Call for ForAgent<$about> {
            const METHOD: &'static str = $same;
            type Reply = $other;
            const FACTS: CallFacts = <$about as Call>::FACTS;
        })+
        $(impl Tell for ForAgent<$of> {
            const METHOD: &'static str = $called;
        })+

        /// Every method with the JSON Schema of what it carries and which side says it, for
        /// the committed contract snapshot.
        #[cfg(feature = "schema")]
        #[must_use]
        pub fn schemas() -> serde_json::Value {
            let mut generator = schemars::SchemaGenerator::default();
            let mut methods = serde_json::Map::new();
            $(methods.insert($method.to_owned(), serde_json::json!({
                "from": "client",
                "params": generator.subschema_for::<$params>(),
                "reply": generator.subschema_for::<$reply>(),
            }));)+
            $(methods.insert($question.to_owned(), serde_json::json!({
                "from": "host",
                "params": generator.subschema_for::<$asked>(),
                "reply": generator.subschema_for::<$answer>(),
            }));)+
            $(methods.insert($name.to_owned(), serde_json::json!({
                "from": "host",
                "params": generator.subschema_for::<$told>(),
            }));)+
            // Either side splits a long message.
            methods[Piece::METHOD]["from"] = serde_json::json!("both");
            $(methods[$same]["for_agent"] = serde_json::json!({
                "params": generator.subschema_for::<ForAgent<$about>>(),
                "reply": generator.subschema_for::<$other>(),
            });)+
            $(methods[$called]["for_agent"] = serde_json::json!({
                "params": generator.subschema_for::<ForAgent<$of>>(),
            });)+
            serde_json::json!({
                "protocol": PROTOCOL,
                "methods": methods,
                "$defs": generator.take_definitions(true),
            })
        }
    };
}

methods! {
    calls {
        Hello => "hello" -> Welcome [in_place],
        Open => "open" -> Moment [in_place],
        History => "history" -> HistoryPage,
        ViewOpen => "view.open" -> ViewMoment [in_place],
        ReadBlocks => "view.history" -> BlockPage,
        ViewClose => "view.close" -> EmptyResult [in_place],
        Place => "place" -> Settled [in_place],
        SendInput => "send" -> Sent [changes in_place],
        SteerInput => "steer" -> Steered [changes in_place],
        TakeQueued => "queue.take" -> Taken [changes in_place],
        DropQueued => "queue.drop" -> EmptyResult [changes in_place],
        SendUnsent => "queue.send" -> Sent [changes in_place],
        RetryTurn => "turn.retry" -> Sent [changes in_place],
        Attach => "attachment" -> StagedFile,
        ReleaseAttachment => "attachment.release" -> EmptyResult,
        Interrupt => "interrupt" -> EmptyResult [changes passes_long],
        RunShell => "shell" -> ShellStarted [changes in_place],
        Set => "set" -> EmptyResult [changes in_place],
        SetBudget => "budget.set" -> EmptyResult [changes in_place],
        Reload => "reload" -> ReloadReport [changes in_place],
        ForkTake => "session.take" -> EmptyResult [changes],
        Apply => "apply" -> ConfigApplied [changes in_place],
        GiveServers => "servers.give" -> ServersGiven [changes in_place],
        OfferBrowser => "browser.offer" -> EmptyResult,
        AskForBrowser => "browser.ask" -> BrowserAllowed,
        OfferCanvases => "canvas.offer" -> EmptyResult,
        ListCanvases => "canvas.list" -> Canvases,
        ReadCanvas => "canvas.get" -> CanvasPage,
        KeepForCanvas => "canvas.keep" -> EmptyResult,
        KeepDrawing => "canvas.keep_drawing" -> EmptyResult,
        SetCanvasIcon => "canvas.set_icon" -> EmptyResult,
        AllowCanvasSite => "canvas.allow" -> EmptyResult [changes],
        CallCanvas => "canvas.call" -> CanvasCalled [changes],
        OpenCanvas => "canvas.open" -> EmptyResult,
        CloseCanvas => "canvas.close" -> EmptyResult,
        ListMcpViews => "mcp_view.list" -> McpViews,
        ReadMcpView => "mcp_view.get" -> McpViewPage,
        AllowMcpViewSites => "mcp_view.sites" -> EmptyResult [changes],
        CallFromMcpView => "mcp_view.call" -> McpViewAnswered [changes],
        ReadForMcpView => "mcp_view.read" -> McpViewAnswered,
        PinMcpView => "mcp_view.pin" -> EmptyResult [changes],
        OfferCommands => "commands.offer" -> EmptyResult,
        CheckPermissions => "permissions.check" -> PermissionCheck,
        CheckGlob => "permission.covers" -> GlobCheck,
        Answer => "answer" -> EmptyResult [passes_long],
        RunSlash => "slash.run" -> SlashEnded [changes in_place],
        CancelSlash => "slash.cancel" -> EmptyResult [passes_long],
        Complete => "complete" -> Completions,
        ReadDetail => "page.detail" -> DetailText,
        FindInPage => "page.find" -> FoundRows,
        ActOnPage => "page.act" -> EmptyResult,
        PreviewAnswer => "page.preview" -> DetailText,
        CloseAside => "aside.close" -> EmptyResult [passes_everything],
        ReadData => "data" -> Data,
        ReadContextUse => "context.use" -> ContextUse,
        ReadChangeViews => "changes.views" -> ChangeViews,
        ReadChanges => "changes" -> ChangeSet,
        ReadFileChanges => "changes.file" -> FileDiff,
        ReadChangedContent => "changes.content" -> BlobPart,
        ReadCommandChanges => "changes.commands" -> CommandChanges,
        ReadSpending => "spending" -> Spent,
        ReadSpendingTotals => "spending.totals" -> SpentTotals,
        ReadModels => "session.models" -> ModelOffers,
        WriteHandoff => "session.handoff" -> HandoffDraft,
        StopHandoff => "session.handoff.stop" -> EmptyResult,
        AskSession => "session.ask" -> SessionAnswer,
        TellSession => "session.tell" -> Steered [changes],
        WaitForSession => "session.wait" -> SessionWaited,
        ReadAutoMerge => "auto_merge.status" -> AutoMergeStatus [in_place],
        StartAutoMerge => "auto_merge.start" -> AutoMergeStarted [changes],
        OpenOwnPull => "auto_merge.open" -> EmptyResult [changes],
        SetAutoMerge => "auto_merge.set" -> EmptyResult [changes],
        StopAutoMerge => "auto_merge.stop" -> EmptyResult [changes],
        ContinueAutoMerge => "auto_merge.continue" -> EmptyResult [changes],
        MergePull => "auto_merge.merge" -> EmptyResult [changes],
        ReadJobs => "jobs.list" -> JobList,
        ReadJobLog => "jobs.log" -> JobLog,
        StopJob => "jobs.stop" -> EmptyResult [changes],
        ReadWorkflowRun => "workflow.read" -> WorkflowLook,
        ReadWorkflowStep => "workflow.step" -> WorkflowStepDetail,
        RepairWorkflowStep => "workflow.repair" -> EmptyResult [changes],
        StopWorkflow => "workflow.stop" -> EmptyResult [changes],
        ResumeWorkflow => "workflow.resume" -> EmptyResult [changes],
        SaveWorkflow => "workflow.save" -> SavedWorkflow [changes],
        PressWidget => "widget.press" -> WidgetAnswer [changes],
        ReadWidgetPage => "widget.page" -> WidgetPage,
        ReadOutput => "output.read" -> OutputPart,
        ReadBlob => "blob.read" -> BlobPart,
        Present => "present" -> EmptyResult,
        Leave => "leave" -> Departed [in_place],
        Stop => "stop" -> EmptyResult [changes passes_long],
    }
    asks {
        AskParams => "ui.ask" -> AskResult,
        PickParams => "ui.pick" -> PickResult,
        PickModel => "ui.model" -> ModelPicked,
        SetUpProvider => "ui.provider" -> ProviderChosen,
        FillIn => "ui.form" -> FilledInputs,
        ShowAgent => "ui.agent" -> EmptyResult,
        ShowPage => "ui.page" -> EmptyResult,
        AskOnPage => "ui.page.ask" -> PageAnswered,
        SwitchTo => "ui.switch" -> Switched,
        RunBrowser => "browser.run" -> BrowserDone,
        DrawCanvas => "canvas.draw" -> CanvasDrawn,
        LookAtCanvas => "canvas.look" -> CanvasSeen,
        RunCommand => "command.run" -> CommandDone,
        RunHook => "hook.run" -> HookAnswer,
    }
    tells {
        StreamItem => "event",
        State => "state",
        Block => "view.block",
        ViewText => "view.text",
        ViewRemoved => "view.removed",
        ViewQueue => "view.queue",
        PlanFacts => "view.plan",
        AgentViewed => "view.agent",
        Print => "ui.print",
        Progress => "ui.progress",
        WarnParams => "ui.warn",
        SubmitParams => "ui.submit",
        FillPrompt => "ui.fill",
        Aside => "ui.aside",
        ChangePage => "ui.page.show",
        SayOnPage => "ui.page.say",
        AgentClosed => "agent.closed",
        AutoMergeStatus => "auto_merge.changed",
        CancelBrowser => "browser.cancel",
        Canvases => "canvas.changed",
        CanvasData => "canvas.data",
        McpViews => "mcp_view.changed",
        CancelCommand => "command.cancel",
        Piece => "piece",
    }
    agents {
        calls {
            Open => "open" -> Moment,
            ViewOpen => "view.open" -> ViewMoment,
            ReadBlocks => "view.history" -> BlockPage,
            ViewClose => "view.close" -> EmptyResult,
            History => "history" -> HistoryPage,
            SendInput => "send" -> AgentTold,
            SteerInput => "steer" -> AgentTold,
            Interrupt => "interrupt" -> AgentInfo,
            ReadOutput => "output.read" -> OutputPart,
        }
        tells {
            StreamItem => "event",
        }
    }
}

/// A call about one of the session's agents, or an event of one: the message as it is
/// for the session, with the agent named beside it.
///
/// [`Open`] watches the agent's session, beside this session and any other agent the
/// client has open, until [`AgentClosed`]. [`History`] reads it whether or not it is
/// open. [`ViewOpen`] gives its conversation as blocks, of an agent that has ended too: its
/// changes come as [`AgentViewed`] until [`AgentClosed`], and [`ReadBlocks`] goes on until
/// [`ViewClose`]. [`SendInput`] and [`SteerInput`] do the same thing: a working agent reads the
/// message before its next model request, and one that has ended goes on with it. They
/// carry no attachments, name nothing to read, and are the sender's own words. [`Interrupt`] ends the agent, with its
/// jobs and everything it started, and is answered when it has. [`ReadOutput`] reads what one of
/// its commands printed, whether or not it is open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForAgent<T> {
    /// As the session names it, which is [`AgentInfo::id`].
    pub agent: String,
    #[serde(flatten)]
    pub call: T,
}

impl<T> ForAgent<T> {
    #[must_use]
    pub fn new(agent: impl Into<String>, call: T) -> Self {
        Self {
            agent: agent.into(),
            call,
        }
    }
}

/// What a message to an agent did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AgentTold {
    pub delivery: AgentSent,
}

impl AgentTold {
    #[must_use]
    pub fn new(delivery: AgentSent) -> Self {
        Self { delivery }
    }
}

/// The session of an agent this client has open closed, and no more of its events or of the
/// changes to its blocks follow. An agent that is put back to work is opened again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AgentClosed {
    pub agent: String,
}

impl AgentClosed {
    #[must_use]
    pub fn new(agent: impl Into<String>) -> Self {
        Self {
            agent: agent.into(),
        }
    }
}

id_type! {
    /// Names a file a client uploaded and has not sent yet.
    AttachmentId
}

/// What connects, which decides how much its presence counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ClientKind {
    /// A person's screen.
    Surface,
    /// A look at a session from somewhere else.
    Preview,
    /// A program, with nobody at it.
    Script,
}

/// The first call of every connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Hello {
    /// The [`PROTOCOL`] the client speaks.
    pub protocol: u32,
    /// The Servo version the client is.
    pub version: String,
    pub client: ClientKind,
    /// What the commands of the session are to have of a surface's environment, for as long
    /// as it is the last one that connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<SurfaceEnv>,
    /// Whether it draws what widgets show. They run only for a surface that does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub widgets: bool,
}

impl Hello {
    /// A client of this build's protocol, from Servo `version`.
    #[must_use]
    pub fn new(client: ClientKind, version: impl Into<String>) -> Self {
        Self {
            protocol: PROTOCOL,
            version: version.into(),
            client,
            env: None,
            widgets: false,
        }
    }

    with_fields!(
        with_protocol => protocol: u32,
        with_env => env: Option<SurfaceEnv>,
        with_widgets => widgets: bool,
    );
}

/// What a host answers [`Hello`] with, whatever protocol the client speaks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Welcome {
    /// The [`PROTOCOL`] the host speaks. When it is not the client's, only
    /// [`Stop`] and [`Leave`] are answered.
    pub protocol: u32,
    /// The Servo version the host is.
    pub version: String,
    pub session_id: SessionId,
    /// What stopping the host would end.
    pub running: Running,
}

impl Welcome {
    /// A host of this build's protocol, from Servo `version`, that owns `session_id`.
    #[must_use]
    pub fn new(session_id: SessionId, version: impl Into<String>, running: Running) -> Self {
        Self {
            protocol: PROTOCOL,
            version: version.into(),
            session_id,
            running,
        }
    }

    with_fields!(with_protocol => protocol: u32);
}

/// The work a host has under way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Running {
    /// Whether a turn or a person's command is running.
    pub turn: bool,
    /// How many messages wait to be read.
    pub queued: usize,
    /// How many background jobs are running.
    pub jobs: usize,
    /// How many agents work or wait for a slot.
    #[serde(default)]
    pub agents: usize,
    /// How many slash commands are running, for whichever client.
    #[serde(default)]
    pub slash: usize,
}

impl Running {
    with_fields!(
        with_turn => turn: bool,
        with_queued => queued: usize,
        with_jobs => jobs: usize,
        with_agents => agents: usize,
        with_slash => slash: usize,
    );
}

/// Join the session: the answer is one moment of it, and [`StreamItem`]s follow
/// from exactly there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Open {
    /// About how many events the newest page holds. The host has its own default
    /// and most.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// The [`Moment::position`] or last `seq` of a client that was here before: it
    /// gets the committed events since, instead of a page. Where those are more than
    /// one message holds it gets the newest, and asks for the others with [`History`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
}

impl Open {
    with_fields!(
        with_limit => limit: Option<usize>,
        with_after => after: Option<u64>,
    );
}

/// Read the page before one the client has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct History {
    /// The `seq` the page ends just before.
    pub before: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl History {
    /// The page that ends just before `before`.
    #[must_use]
    pub fn new(before: u64) -> Self {
        Self {
            before,
            limit: None,
        }
    }

    with_fields!(with_limit => limit: Option<usize>);
}

/// Give the conversation as [blocks](crate::view), and every change to it from there on. It is
/// apart from [`Open`], which gives the events that they are made from: a client asks for the
/// one or the other. [`ReadBlocks`] reads the blocks that are not in the answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ViewOpen {
    /// About how many of the newest blocks, or [`VIEW_LIMIT`](crate::view::VIEW_LIMIT).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl ViewOpen {
    with_fields!(with_limit => limit: Option<usize>);
}

/// Stop the changes that follow [`ViewOpen`], and forget its blocks. Nothing happens when it is
/// not open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ViewClose {}

/// A change to the blocks of an agent that this client has [open](ViewOpen).
///
/// It is not [`ForAgent`]: a block can say something of another agent itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AgentViewed {
    /// As the session names it, which is [`AgentInfo::id`].
    pub agent: String,
    pub change: ViewChange,
}

impl AgentViewed {
    #[must_use]
    pub fn new(agent: impl Into<String>, change: ViewChange) -> Self {
        Self {
            agent: agent.into(),
            change,
        }
    }
}

/// Settle where the session goes on, which a surface asks right before the first message
/// it sends. A new session can move to a worktree of its own then, as another session of the
/// same host.
///
/// Whatever else is sent to the session waits until that is settled and goes to the session
/// that is left. Asked again, it answers the same. If it fails, nothing has moved, and the
/// next one that asks tries again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Place {
    /// The session that the next message of this client was typed in, when this one took its
    /// place. What the message names is read there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<SessionId>,
}

impl Place {
    with_fields!(with_from => from: Option<SessionId>);
}

/// Where the session goes on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Settled {
    /// What to tell the person: which worktree it got, or why it got none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The session that took its place. Nothing when it stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved: Option<Moved>,
}

impl Settled {
    with_fields!(
        with_note => note: Option<String>,
        with_moved => moved: Option<Moved>,
    );
}

/// The session that took the place of another. Its host is running, and is found as the one
/// of any session is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Moved {
    pub session_id: SessionId,
    /// The folder it works in. Nothing for one that is not UTF-8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// What there is to say of how it was opened.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
}

impl Moved {
    #[must_use]
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            cwd: None,
            warnings: Vec::new(),
        }
    }

    with_fields!(
        with_cwd => cwd: Option<PathBuf>,
        with_warnings => warnings: Vec<Warning>,
    );
}

/// A message as it goes over the connection: all of an [`Input`](crate::Input) but its files,
/// which each call names in its own way.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MessageBody {
    pub text: String,
    /// Where in `text` the person typed the name of a file or a skill, in bytes: see
    /// [`Input::expand`](crate::Input::expand). A client that has no person at it sends
    /// none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expand: Vec<Range<usize>>,
    /// Which bytes of what the person typed came from their keyboard: see
    /// [`Input::keyed`](crate::Input::keyed). A client that cannot tell sends none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keyed: Vec<Range<usize>>,
    /// Lines of files that the person selected: see
    /// [`Input::excerpts`](crate::Input::excerpts). An agent takes none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excerpts: Vec<Excerpt>,
    /// Whether it goes ahead of the messages that already wait, as in
    /// [`Input::front`](crate::Input::front): a person who edits the one that is next
    /// gets it back where it was. An agent reads its messages in the order they come,
    /// and takes no notice of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub front: bool,
    /// Where the text came from, when it is not the sender's own: see
    /// [`Input::from`](crate::Input::from).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The line as the person typed it, when `text` is not that: see
    /// [`Input::typed`](crate::Input::typed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<String>,
    /// A name of the client's own for this message: see
    /// [`Input::send_id`](crate::Input::send_id). A client that heard no answer sends the
    /// same message again with the same name, and it is sent once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_id: Option<QueueId>,
    /// What the session is held to for a run that begins with this message: see
    /// [`Input::terms`](crate::Input::terms). Refused as `busy` while anything is at work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms: Option<RunTerms>,
    /// What is read right after it, as words that are not its sender's: see
    /// [`Input::beside`](crate::Input::beside).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beside: Vec<OutsideText>,
}

impl MessageBody {
    /// A message that says `text`.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// `input` without its files, and the files. Both this and
    /// [`into_input`](Self::into_input) name every field, so that neither can leave one out.
    #[must_use]
    pub fn of(input: crate::Input) -> (Self, Vec<crate::Attachment>) {
        let crate::Input {
            text,
            attachments,
            front,
            expand,
            keyed,
            excerpts,
            from,
            typed,
            send_id,
            terms,
            beside,
        } = input;
        let message = Self {
            text,
            expand,
            keyed,
            excerpts,
            front,
            from,
            typed,
            send_id,
            terms: terms.map(|terms| *terms),
            beside,
        };
        (message, attachments)
    }

    /// The message with `attachments` as its files.
    #[must_use]
    pub fn into_input(self, attachments: Vec<crate::Attachment>) -> crate::Input {
        let Self {
            text,
            expand,
            keyed,
            excerpts,
            front,
            from,
            typed,
            send_id,
            terms,
            beside,
        } = self;
        crate::Input {
            text,
            attachments,
            front,
            expand,
            keyed,
            excerpts,
            from,
            typed,
            send_id,
            terms: terms.map(Box::new),
            beside,
        }
    }
}

/// The builders of a call that carries a [`MessageBody`].
macro_rules! of_the_message {
    ($($name:ident => $field:ident: $type:ty),* $(,)?) => {
        $(
            #[must_use]
            pub fn $name(mut self, $field: $type) -> Self {
                self.message.$field = $field;
                self
            }
        )*
    };
}

/// Send a message as a turn of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SendInput {
    #[serde(flatten)]
    pub message: MessageBody,
    /// Files uploaded with [`Attach`]. They go with the message, also when it is refused: one
    /// that is sent again needs them uploaded again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentId>,
}

impl SendInput {
    /// A message that says `text`.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self::of(MessageBody::new(text))
    }

    /// `message`, with no files yet.
    #[must_use]
    pub fn of(message: MessageBody) -> Self {
        Self {
            message,
            attachments: Vec::new(),
        }
    }

    with_fields!(with_attachments => attachments: Vec<AttachmentId>);

    of_the_message!(
        with_expand => expand: Vec<Range<usize>>,
        with_keyed => keyed: Vec<Range<usize>>,
        with_excerpts => excerpts: Vec<Excerpt>,
        with_front => front: bool,
        with_from => from: Option<String>,
        with_typed => typed: Option<String>,
        with_send_id => send_id: Option<QueueId>,
        with_terms => terms: Option<RunTerms>,
        with_beside => beside: Vec<OutsideText>,
    );
}

/// The turn a message will be read in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Sent {
    pub turn_id: TurnId,
}

impl Sent {
    #[must_use]
    pub fn new(turn_id: TurnId) -> Self {
        Self { turn_id }
    }
}

/// Go on with the newest turn, which failed, as a turn of its own and without a new message.
/// It asks the model that is chosen now, with what the log has. Refused as `busy` while a turn
/// runs, and as `not_available` when the newest turn did not fail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RetryTurn {}

impl RetryTurn {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

/// Set what this session and its agents may cost in all, in place of
/// `budgeting.limits.cost`. The log keeps it for a resume, and [`ReadSpendingTotals`] says
/// what it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SetBudget {
    /// US dollars, above zero. Absent or `null` for no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}

impl SetBudget {
    #[must_use]
    pub fn new(cost_micros: Option<u64>) -> Self {
        Self {
            cost: cost_micros.map(|micros| micros as f64 / MICROS_PER_USD),
        }
    }

    /// The limit in millionths of a US dollar.
    ///
    /// # Errors
    ///
    /// It is no amount above zero.
    pub fn cost_micros(&self) -> Result<Option<u64>, String> {
        let Some(cost) = self.cost else {
            return Ok(None);
        };
        let micros = (cost * MICROS_PER_USD).round();
        // Up to what a float holds exactly, which is nine billion dollars.
        if (1.0..=9.0e15).contains(&micros) {
            Ok(Some(micros as u64))
        } else {
            Err(format!(
                "{cost} is no budget: use an amount above zero, or null for none"
            ))
        }
    }
}

const MICROS_PER_USD: f64 = 1.0e6;

/// Send a message into the turn that is running, or as a turn of its own when none
/// can read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SteerInput {
    #[serde(flatten)]
    pub message: MessageBody,
    /// As for [`SendInput::attachments`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentId>,
}

impl SteerInput {
    /// A message that says `text`.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self::of(MessageBody::new(text))
    }

    /// `message`, with no files yet.
    #[must_use]
    pub fn of(message: MessageBody) -> Self {
        Self {
            message,
            attachments: Vec::new(),
        }
    }

    with_fields!(with_attachments => attachments: Vec<AttachmentId>);

    of_the_message!(
        with_expand => expand: Vec<Range<usize>>,
        with_keyed => keyed: Vec<Range<usize>>,
        with_excerpts => excerpts: Vec<Excerpt>,
        with_from => from: Option<String>,
        with_typed => typed: Option<String>,
        with_send_id => send_id: Option<QueueId>,
        with_beside => beside: Vec<OutsideText>,
    );
}

/// Where a steered message went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DeliveryKind {
    /// Into the running turn.
    Steered,
    /// Into the queue, as a turn of its own.
    Queued,
}

/// Where a steered message went, and the turn that reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Steered {
    pub delivery: DeliveryKind,
    pub turn_id: TurnId,
}

impl Steered {
    #[must_use]
    pub fn new(delivery: DeliveryKind, turn_id: TurnId) -> Self {
        Self { delivery, turn_id }
    }
}

/// Take back a message nobody has read yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TakeQueued {
    pub queue_id: QueueId,
}

impl TakeQueued {
    #[must_use]
    pub fn new(queue_id: QueueId) -> Self {
        Self { queue_id }
    }
}

/// A message that was taken back, as it was typed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Taken {
    #[serde(flatten)]
    pub message: MessageBody,
    /// Its files, held for this client so that sending it again uploads nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<StagedFile>,
}

impl Taken {
    #[must_use]
    pub fn new(text: impl Into<String>, attachments: Vec<StagedFile>) -> Self {
        Self::of(MessageBody::new(text), attachments)
    }

    /// `message`, with `attachments` held for its taker.
    #[must_use]
    pub fn of(message: MessageBody, attachments: Vec<StagedFile>) -> Self {
        Self {
            message,
            attachments,
        }
    }

    of_the_message!(
        with_expand => expand: Vec<Range<usize>>,
        with_keyed => keyed: Vec<Range<usize>>,
        with_excerpts => excerpts: Vec<Excerpt>,
        with_beside => beside: Vec<OutsideText>,
    );
}

/// Drop a message that nobody has read yet, or that was not sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DropQueued {
    pub queue_id: QueueId,
}

impl DropQueued {
    #[must_use]
    pub fn new(queue_id: QueueId) -> Self {
        Self { queue_id }
    }
}

/// Send a message that was not sent when the session was last open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SendUnsent {
    pub queue_id: QueueId,
}

impl SendUnsent {
    #[must_use]
    pub fn new(queue_id: QueueId) -> Self {
        Self { queue_id }
    }
}

/// Upload a file for a message that is sent later.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Attach {
    pub name: String,
    /// Base64 of the file.
    pub data_b64: String,
}

impl Attach {
    #[must_use]
    pub fn new(name: impl Into<String>, data_b64: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            data_b64: data_b64.into(),
        }
    }
}

/// Prints the name and the size, never the file.
impl std::fmt::Debug for Attach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Attach")
            .field("name", &self.name)
            .field("data_b64", &self.data_b64.len())
            .finish()
    }
}

/// A file the host holds for this client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StagedFile {
    pub attachment_id: AttachmentId,
    /// The name as the session keeps it.
    pub name: String,
    /// Its media type, read from its first bytes.
    #[serde(default)]
    pub kind: String,
    /// How large it is.
    #[serde(default)]
    pub bytes: u64,
    /// The hash of its bytes, in lower-case hex.
    #[serde(default)]
    pub sha256: String,
}

impl StagedFile {
    #[must_use]
    pub fn new(attachment_id: AttachmentId, name: impl Into<String>) -> Self {
        Self {
            attachment_id,
            name: name.into(),
            kind: String::new(),
            bytes: 0,
            sha256: String::new(),
        }
    }

    with_fields!(
        with_kind => kind: String,
        with_bytes => bytes: u64,
        with_sha256 => sha256: String,
    );
}

/// Let go of an uploaded file that no message will name. One the host no longer holds
/// changes nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReleaseAttachment {
    pub attachment_id: AttachmentId,
}

impl ReleaseAttachment {
    #[must_use]
    pub fn new(attachment_id: AttachmentId) -> Self {
        Self { attachment_id }
    }
}

/// Stop the turn or command that is running. An idle session is unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Interrupt {
    /// Whether every background job is stopped too.
    #[serde(default)]
    pub jobs: bool,
    /// Whether the run that began with a message's [terms](MessageBody::terms) ends too, with
    /// the agents and jobs that it started. It can wait for those while no turn is running.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub run: bool,
}

impl Interrupt {
    with_fields!(with_jobs => jobs: bool, with_run => run: bool);
}

/// Run a command for the person, outside any turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunShell {
    pub command: String,
}

impl RunShell {
    #[must_use]
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
        }
    }
}

/// The command that started, which its `shell.*` events name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ShellStarted {
    pub shell_id: CallId,
}

impl ShellStarted {
    #[must_use]
    pub fn new(shell_id: CallId) -> Self {
        Self { shell_id }
    }
}

/// Change one thing about the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Set {
    /// The model the next turns ask, as `provider/model`.
    Model(String),
    /// The effort the next turns ask for; `None` is the model's own default.
    Effort(Option<String>),
    /// What a listing calls the session.
    Name(String),
    /// What happens to the commands no entry decides, from the next one on.
    Mode(PermissionMode),
}

/// Load config and plugins again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Reload {}

/// Have a config that was just changed apply, when the work that is running ends at the
/// latest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Apply {}

/// Ask what would happen to a line if the model ran it now. Nothing of it is run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CheckPermissions {
    pub line: String,
}

impl CheckPermissions {
    #[must_use]
    pub fn new(line: impl Into<String>) -> Self {
        Self { line: line.into() }
    }
}

/// Ask whether a glob would cover what a permission question that waits asks about, before
/// it is answered with that glob. Nothing is remembered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CheckGlob {
    pub permission_id: PermissionId,
    /// Which of the `items` of the question, counted from 0.
    #[serde(default)]
    pub item: u32,
    pub glob: String,
}

impl CheckGlob {
    #[must_use]
    pub fn new(permission_id: PermissionId, item: u32, glob: impl Into<String>) -> Self {
        Self {
            permission_id,
            item,
            glob: glob.into(),
        }
    }
}

/// Answer the one request it names. A request that is not pending is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
#[non_exhaustive]
pub enum Answer {
    Approval {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
    },
    Question {
        question_id: QuestionId,
        reply: QuestionReply,
    },
    /// [`PermissionAnswer::Always`] is a request here: the host writes the entries to
    /// the owner's config before it answers. One it cannot write is allowed for the
    /// session only, and a [`WarnParams`] says why.
    Permission {
        permission_id: PermissionId,
        answer: PermissionAnswer,
    },
    /// The owner's answer to a grant request.
    Grant {
        grant_id: crate::GrantId,
        decision: crate::GrantDecision,
    },
}

/// Run a slash command for the person at this client. Its answer comes when the
/// command has ended; what it shows comes before that, as `ui.*`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunSlash {
    /// The name or an alias, without the slash.
    pub name: String,
    #[serde(default)]
    pub args: String,
}

impl RunSlash {
    #[must_use]
    pub fn new(name: impl Into<String>, args: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            args: args.into(),
        }
    }
}

/// How a slash command ended, when it did not fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SlashOutcome {
    Done,
    /// It was cancelled, and changed nothing.
    Cancelled,
}

/// The answer to [`RunSlash`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SlashEnded {
    pub outcome: SlashOutcome,
    /// Whether it said that it did what was asked of it, which it says when nothing else
    /// shows that it did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

impl SlashEnded {
    /// How a command ended that did not say whether it did its work.
    #[must_use]
    pub fn new(outcome: SlashOutcome) -> Self {
        Self {
            outcome,
            done: false,
        }
    }

    with_fields!(with_done => done: bool);
}

/// Ask for the ways to finish what the person at this client types. It changes nothing,
/// so a client asks again as they go on typing, and reads only the last answer.
///
/// What [`State`] says already is not asked for: the commands and the skills there are.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Complete {
    /// The name of a file: see [`SessionOps::complete`](crate::SessionOps::complete).
    File {
        /// What was typed after the `@`, without the quotes around it.
        typed: String,
    },
    /// What the project numbers: see
    /// [`SessionOps::complete_reference`](crate::SessionOps::complete_reference).
    Reference {
        /// The digits typed after the `#`.
        typed: String,
    },
    /// Another session: see
    /// [`SessionOps::complete_session`](crate::SessionOps::complete_session).
    Session {
        /// What was typed after the `&`, with the quote that opens a title.
        typed: String,
        /// Whether those of other projects count too.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
    },
    /// The arguments of a slash command, as the command offers them.
    Arguments {
        /// The name or an alias, without the slash.
        command: String,
        /// Everything typed after the name.
        typed: String,
    },
}

impl Complete {
    #[must_use]
    pub fn file(typed: impl Into<String>) -> Self {
        Self::File {
            typed: typed.into(),
        }
    }

    #[must_use]
    pub fn reference(typed: impl Into<String>) -> Self {
        Self::Reference {
            typed: typed.into(),
        }
    }

    #[must_use]
    pub fn session(typed: impl Into<String>, all: bool) -> Self {
        Self::Session {
            typed: typed.into(),
            all,
        }
    }

    #[must_use]
    pub fn arguments(command: impl Into<String>, typed: impl Into<String>) -> Self {
        Self::Arguments {
            command: command.into(),
            typed: typed.into(),
        }
    }
}

/// Cancel the slash command this client is running. One that does not allow it is
/// refused and goes on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CancelSlash {}

/// An MCP server that a client knows and the session has for as long as its host runs. It is
/// the owner's, and in no config.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GivenServer {
    /// What the client calls it. The session makes a name for its command from that.
    pub name: String,
    #[serde(flatten)]
    pub reached: ServerReached,
}

impl GivenServer {
    #[must_use]
    pub fn new(name: impl Into<String>, reached: ServerReached) -> Self {
        Self {
            name: name.into(),
            reached,
        }
    }
}

/// How a [`GivenServer`] is reached.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "transport", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ServerReached {
    /// A program that speaks on its standard input and output.
    Stdio {
        command: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
    },
    Sse {
        url: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
    },
}

/// Prints what kind it is, never how it is reached: all of that can hold a secret.
impl std::fmt::Debug for ServerReached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Stdio { .. } => "Stdio",
            Self::Http { .. } => "Http",
            Self::Sse { .. } => "Sse",
        })
    }
}

/// Prints the name only, as [`ServerReached`] does.
impl std::fmt::Debug for GivenServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GivenServer")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Give the session `servers` in place of those that a client gave it before. They are in use
/// once no turn runs, and stay when the client leaves, except for those on this machine's
/// loopback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GiveServers {
    pub servers: Vec<GivenServer>,
}

impl GiveServers {
    #[must_use]
    pub fn new(servers: Vec<GivenServer>) -> Self {
        Self { servers }
    }
}

/// What came of [`GiveServers`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ServersGiven {
    /// Whether the turn that runs has to end first. Nothing is known of them until then.
    pub waits: bool,
    /// What came of each, in the order they were given. The project's own servers that wait for
    /// an approval come after them.
    pub servers: Vec<ServerOutcome>,
}

impl ServersGiven {
    #[must_use]
    pub fn new(waits: bool, servers: Vec<ServerOutcome>) -> Self {
        Self { waits, servers }
    }
}

/// What came of one [`GivenServer`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ServerOutcome {
    /// What the client calls it.
    pub name: String,
    /// The command it is, or nothing for one that is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Its program or the address of its host, or why it is left out.
    pub detail: String,
}

impl ServerOutcome {
    #[must_use]
    pub fn used(
        name: impl Into<String>,
        command: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            command: Some(command.into()),
            detail: detail.into(),
        }
    }

    #[must_use]
    pub fn left_out(name: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            command: None,
            detail: why.into(),
        }
    }
}

/// Read what opening a row of a page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadDetail {
    pub page_id: u64,
    /// The row, counted from zero.
    pub row: usize,
    /// Which of the things behind a row of a browser. A table has only one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<Sheet>,
}

impl ReadDetail {
    #[must_use]
    pub fn new(page_id: u64, row: usize) -> Self {
        Self {
            page_id,
            row,
            sheet: None,
        }
    }

    with_fields!(with_sheet => sheet: Option<Sheet>);
}

/// Look for text in everything behind the rows of a browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FindInPage {
    pub page_id: u64,
    pub text: String,
}

impl FindInPage {
    #[must_use]
    pub fn new(page_id: u64, text: impl Into<String>) -> Self {
        Self {
            page_id,
            text: text.into(),
        }
    }
}

/// Do something on a page that is [`ShowPage::open`]. It is answered once the command has
/// done it, and the page takes no other act until then.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ActOnPage {
    pub page_id: u64,
    #[serde(flatten)]
    pub act: PageAct,
}

impl ActOnPage {
    #[must_use]
    pub fn new(page_id: u64, act: PageAct) -> Self {
        Self { page_id, act }
    }
}

/// Read what a text comes to that is being typed in answer to an [`AskOnPage`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PreviewAnswer {
    pub page_id: u64,
    pub text: String,
}

impl PreviewAnswer {
    #[must_use]
    pub fn new(page_id: u64, text: impl Into<String>) -> Self {
        Self {
            page_id,
            text: text.into(),
        }
    }
}

/// The rows that say it, in ascending order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FoundRows {
    pub rows: Vec<usize>,
}

impl FoundRows {
    #[must_use]
    pub fn new(rows: Vec<usize>) -> Self {
        Self { rows }
    }
}

/// The text behind a row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DetailText {
    /// What is behind a row of a table.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// What is behind a row of a browser.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<PagePart>,
}

impl DetailText {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            parts: Vec::new(),
        }
    }

    #[must_use]
    pub fn parts(parts: Vec<PagePart>) -> Self {
        Self {
            text: String::new(),
            parts,
        }
    }
}

/// Close an aside, which ends the work behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CloseAside {
    pub aside_id: u64,
}

impl CloseAside {
    #[must_use]
    pub fn new(aside_id: u64) -> Self {
        Self { aside_id }
    }
}

/// Read which states of the files can be compared now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadChangeViews {}

/// The states of the files that can be compared, in the order to offer them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ChangeViews {
    pub views: Vec<ChangeView>,
}

impl ChangeViews {
    #[must_use]
    pub fn new(views: Vec<ChangeView>) -> Self {
        Self { views }
    }
}

/// Read how full the session's context is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadContextUse {}

/// Read what the session and everything below it spent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadSpending {}

/// What the session and everything below it spent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Spent {
    /// Absent when no plugin keeps count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<SpendingReport>,
}

impl Spent {
    #[must_use]
    pub fn new(report: Option<SpendingReport>) -> Self {
        Self { report }
    }
}

/// Read the sums of what the session and everything below it spent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadSpendingTotals {}

/// The sums of what the session and everything below it spent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SpentTotals {
    /// Absent when no plugin keeps count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totals: Option<SpendingTotals>,
}

impl SpentTotals {
    #[must_use]
    pub fn new(totals: Option<SpendingTotals>) -> Self {
        Self { totals }
    }
}

/// Read which files differ in one view, as they are now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadChanges {
    pub view: ChangeView,
}

impl ReadChanges {
    #[must_use]
    pub fn new(view: ChangeView) -> Self {
        Self { view }
    }
}

/// Read how one file differs, as it was when the set it is from was made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadFileChanges {
    /// What [`ReadChanges`] answered, with no other file in it.
    pub set: ChangeSet,
    /// How many unchanged lines to have before and after each change, 3 when absent. A
    /// number larger than any file gives all of its lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub around: Option<u32>,
}

impl ReadFileChanges {
    #[must_use]
    pub fn new(set: ChangeSet) -> Self {
        Self { set, around: None }
    }

    /// With up to `around` unchanged lines before and after each change.
    #[must_use]
    pub fn with_around(mut self, around: u32) -> Self {
        self.around = Some(around);
        self
    }
}

/// Read a stretch of one file as it was before or after the change, at most 2 MiB at a time,
/// for a surface that shows something else than its lines. One of more than 32 MiB is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadChangedContent {
    /// What [`ReadChanges`] answered, with no other file in it.
    pub set: ChangeSet,
    pub side: ChangeSide,
    /// Where to start, in bytes.
    #[serde(default)]
    pub offset: u64,
}

impl ReadChangedContent {
    #[must_use]
    pub fn new(set: ChangeSet, side: ChangeSide, offset: u64) -> Self {
        Self { set, side, offset }
    }
}

/// Read what each of some commands changed, for a surface that shows it beside them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadCommandChanges {
    /// The ids of their calls.
    pub calls: Vec<String>,
}

impl ReadCommandChanges {
    #[must_use]
    pub fn new(calls: Vec<String>) -> Self {
        Self { calls }
    }
}

/// What commands changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CommandChanges {
    /// One with the view [`ChangeView::Command`] for each command that changed a file, as far
    /// as it is still kept. [`ReadFileChanges`] takes them.
    pub sets: Vec<ChangeSet>,
}

impl CommandChanges {
    #[must_use]
    pub fn new(sets: Vec<ChangeSet>) -> Self {
        Self { sets }
    }
}

/// The most bytes of an output that [`ReadOutput`] answers with.
pub const OUTPUT_PART_MOST: usize = 256 * 1024;

/// Read what a command printed, from the file that all of it was saved in, as
/// [`SessionDriver::read_output`](crate::SessionDriver::read_output) does.
///
/// For a command of which a surface has only the beginning and the end. The answer goes up
/// to the end of a line where it can, so [`OutputPart::next`] says where to go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadOutput {
    /// The event that the command ended with:
    /// [`CommandOutput::saved`](super::view::CommandOutput::saved).
    pub seq: u64,
    /// Where to start, in bytes.
    #[serde(default)]
    pub offset: u64,
    /// The most bytes to read. There is a default and a most of 256 KiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl ReadOutput {
    #[must_use]
    pub fn new(seq: u64, offset: u64) -> Self {
        Self {
            seq,
            offset,
            limit: None,
        }
    }

    with_fields!(with_limit => limit: Option<usize>);
}

/// A stretch of what a command printed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OutputPart {
    /// Without the control sequences, so it can have fewer bytes than were read.
    pub text: String,
    /// Where the rest starts. Absent at the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
    /// How many bytes the whole output has.
    pub bytes: u64,
}

impl OutputPart {
    #[must_use]
    pub fn new(text: impl Into<String>, next: Option<u64>, bytes: u64) -> Self {
        Self {
            text: text.into(),
            next,
            bytes,
        }
    }
}

/// The most bytes of a file that [`ReadBlob`] answers with.
pub const BLOB_PART_MOST: usize = 2 * 1024 * 1024;

/// Tell a widget that its button was pressed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PressWidget {
    /// The name of the widget.
    pub widget: String,
    /// The id of the button, as the widget gave it.
    pub id: String,
}

impl PressWidget {
    #[must_use]
    pub fn new(widget: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            widget: widget.into(),
            id: id.into(),
        }
    }
}

/// Read what is on the page of a widget.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadWidgetPage {
    /// The name of the widget.
    pub widget: String,
}

impl ReadWidgetPage {
    #[must_use]
    pub fn new(widget: impl Into<String>) -> Self {
        Self {
            widget: widget.into(),
        }
    }
}

/// Read a file that was sent with a message, as
/// [`SessionDriver::read_blob`](crate::SessionDriver::read_blob) does, a part of at most
/// 2 MiB at a time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadBlob {
    pub blob: BlobRef,
    /// Where to start, in bytes.
    #[serde(default)]
    pub offset: u64,
}

impl ReadBlob {
    #[must_use]
    pub fn new(blob: BlobRef, offset: u64) -> Self {
        Self { blob, offset }
    }
}

/// A stretch of a file.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BlobPart {
    /// Base64 of this part alone.
    pub data_b64: String,
    /// Where the rest starts. Absent at the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
    /// How many bytes the whole file has.
    pub bytes: u64,
}

impl BlobPart {
    #[must_use]
    pub fn new(data_b64: impl Into<String>, next: Option<u64>, bytes: u64) -> Self {
        Self {
            data_b64: data_b64.into(),
            next,
            bytes,
        }
    }
}

/// Prints the sizes, never the file.
impl std::fmt::Debug for BlobPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlobPart")
            .field("data_b64", &self.data_b64.len())
            .field("next", &self.next)
            .field("bytes", &self.bytes)
            .finish()
    }
}

/// Read the models the session could ask, as
/// [`SessionDriver::models`](crate::SessionDriver::models) does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadModels {
    /// Whether to ask every provider again.
    #[serde(default)]
    pub refresh: bool,
}

impl ReadModels {
    #[must_use]
    pub fn new(refresh: bool) -> Self {
        Self { refresh }
    }
}

/// Have the session's model write the message that hands its work to somebody who knows
/// nothing of it, as [`SessionDriver::handoff`](crate::SessionDriver::handoff) does.
///
/// Nothing is started or sent: the owner reads the text and edits it first. What they send
/// then begins a session that is [started](crate::NewSession::handed_off_from) from this one,
/// with [`SendInput::typed`] holding `next`, so that a text a model wrote never counts as
/// something the owner asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WriteHandoff {
    /// What comes next, as the owner typed it. Empty for whatever is left to do.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub next: String,
    #[serde(default)]
    pub to: HandoffTo,
}

impl WriteHandoff {
    #[must_use]
    pub fn new(next: impl Into<String>, to: HandoffTo) -> Self {
        Self {
            next: next.into(),
            to,
        }
    }
}

/// Who gets the work, which the model that writes the message is told.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HandoffTo {
    #[default]
    NewSession,
    Agent {
        name: String,
        /// What its definition says of it.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        about: String,
    },
    Workflow {
        name: String,
        /// What its file says of it.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        about: String,
    },
}

/// A handoff as the model wrote it, for the owner to edit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct HandoffDraft {
    pub text: String,
    /// Whether the model was cut off at its output limit, so that the end is missing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut_off: bool,
}

impl HandoffDraft {
    #[must_use]
    pub fn new(text: impl Into<String>, cut_off: bool) -> Self {
        Self {
            text: text.into(),
            cut_off,
        }
    }
}

/// Stop what this client asked for with [`WriteHandoff`], which is then answered with an
/// error. One that is over is left as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StopHandoff {}

impl StopHandoff {
    #[must_use]
    pub fn new() -> Self {
        Self {}
    }
}

/// Have a copy of this session answer what the model of another session of the owner's asks,
/// as [`SessionDriver::answer_other`](crate::SessionDriver::answer_other) does.
///
/// The session goes on undisturbed and its model reads neither. It records
/// `session.asked`, and nothing of what the copy used, which the session that asks counts as
/// its own. Closing the connection stops the copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AskSession {
    /// The session that asks.
    pub from: SessionId,
    /// What that one is called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub question: String,
    /// Whether the answer to the call before was a command, so that this one is the last try.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
    /// What the session that asks may not read. A session that may read any of it refuses,
    /// because its answer could quote that.
    pub closed: ReadLimits,
}

impl AskSession {
    #[must_use]
    pub fn new(from: SessionId, question: impl Into<String>, closed: ReadLimits) -> Self {
        Self {
            from,
            title: None,
            question: question.into(),
            again: false,
            closed,
        }
    }

    #[must_use]
    pub fn with_title(mut self, title: Option<String>) -> Self {
        self.title = title;
        self
    }

    #[must_use]
    pub fn with_again(mut self, again: bool) -> Self {
        self.again = again;
        self
    }
}

/// Have the session take a message from another one of the owner's. It is in the log before
/// the answer, holds the session to `limits` until the owner writes there, and approves
/// nothing. [`Steered`] says whether the turn that runs reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TellSession {
    /// The session that writes.
    pub from: SessionId,
    /// What that one is called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub text: String,
    /// What that one is held to.
    pub limits: super::SessionLimits,
    /// When the owner last wrote there, as its log says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_wrote: Option<String>,
    /// The most messages that go between the two without a word from the owner. The lower
    /// one of both sessions counts.
    pub message_limit: u64,
}

impl TellSession {
    #[must_use]
    pub fn new(
        from: SessionId,
        text: impl Into<String>,
        limits: super::SessionLimits,
        message_limit: u64,
    ) -> Self {
        Self {
            from,
            title: None,
            text: text.into(),
            limits,
            owner_wrote: None,
            message_limit,
        }
    }

    #[must_use]
    pub fn with_title(mut self, title: Option<String>) -> Self {
        self.title = title;
        self
    }

    #[must_use]
    pub fn with_owner_wrote(mut self, at: Option<String>) -> Self {
        self.owner_wrote = at;
        self
    }
}

/// Wait until the session has nothing left to do, for another one of the owner's that `wake`
/// has wait for it. A client that leaves takes the wait back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WaitForSession {
    /// The session that waits.
    pub from: SessionId,
    /// What that one may not read. A reply that could quote it is left out.
    pub closed: ReadLimits,
    /// Answer at once with how it stands.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub at_once: bool,
}

impl WaitForSession {
    #[must_use]
    pub fn new(from: SessionId, closed: ReadLimits, at_once: bool) -> Self {
        Self {
            from,
            closed,
            at_once,
        }
    }
}

/// What came of [`WaitForSession`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionWaited {
    pub how: super::SessionEnd,
    /// Its last reply, unless it has none or is not done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<SessionReply>,
    /// Why its last reply is left out, when it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_out: Option<String>,
}

impl SessionWaited {
    #[must_use]
    pub fn new(how: super::SessionEnd, reply: Option<SessionReply>) -> Self {
        Self {
            how,
            reply,
            left_out: None,
        }
    }

    #[must_use]
    pub fn with_left_out(mut self, why: Option<String>) -> Self {
        self.left_out = why;
        self
    }
}

/// The last reply of a session that another one waited for. It is a message to that one, so
/// it comes with what one holds the reader to, as in [`TellSession`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionReply {
    pub text: String,
    /// What the session is held to.
    pub limits: super::SessionLimits,
    /// When the owner last wrote there, as its log says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_wrote: Option<String>,
    /// As [`TellSession::message_limit`].
    pub message_limit: u64,
}

impl SessionReply {
    #[must_use]
    pub fn new(
        text: impl Into<String>,
        limits: super::SessionLimits,
        owner_wrote: Option<String>,
        message_limit: u64,
    ) -> Self {
        Self {
            text: text.into(),
            limits,
            owner_wrote,
            message_limit,
        }
    }
}

/// What a session may not read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadLimits {
    /// Paths that are closed with all that is below them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<PathBuf>,
    /// The `ask` and `deny` entries about reading files, as they are written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<ReadRule>,
}

impl ReadLimits {
    #[must_use]
    pub fn new(paths: Vec<PathBuf>, rules: Vec<ReadRule>) -> Self {
        Self { paths, rules }
    }
}

/// One entry about reading files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadRule {
    pub pattern: String,
    pub verdict: PermissionVerdict,
}

impl ReadRule {
    #[must_use]
    pub fn new(pattern: impl Into<String>, verdict: PermissionVerdict) -> Self {
        Self {
            pattern: pattern.into(),
            verdict,
        }
    }
}

/// What came of [`AskSession`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionAnswer {
    pub end: AnswerEnd,
    /// The answer, or with [`AnswerEnd::Failed`] what went wrong.
    pub text: String,
    /// What the copy used, one for each request that went out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used: Vec<RequestUsed>,
}

impl SessionAnswer {
    #[must_use]
    pub fn new(end: AnswerEnd, text: impl Into<String>, used: Vec<RequestUsed>) -> Self {
        Self {
            end,
            text: text.into(),
            used,
        }
    }
}

/// How the answer of a [`SessionAnswer`] ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AnswerEnd {
    Complete,
    /// The model reached its output limit, so the end is missing.
    CutOff,
    Refused,
    /// The model called a command in place of answering. It ran nothing.
    CalledCommand,
    /// There is no answer. Also what this build does not know.
    #[default]
    #[serde(other)]
    Failed,
}

/// What one request used that another session pays for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RequestUsed {
    pub model: ModelRef,
    pub usage: Usage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_ttl: Option<CacheTtl>,
    /// Why the reply ended. Absent for one that was cut off, whose usage is an estimate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish: Option<FinishReason>,
    #[serde(default)]
    pub latency_ms: u64,
}

impl RequestUsed {
    #[must_use]
    pub fn new(model: ModelRef, usage: Usage) -> Self {
        Self {
            model,
            usage,
            cache_ttl: None,
            finish: None,
            latency_ms: 0,
        }
    }

    #[must_use]
    pub fn with_cache_ttl(mut self, cache_ttl: Option<CacheTtl>) -> Self {
        self.cache_ttl = cache_ttl;
        self
    }

    /// Its reply came to its end, for the reason `finish`, after `latency_ms`.
    #[must_use]
    pub fn finished(mut self, finish: FinishReason, latency_ms: u64) -> Self {
        self.finish = Some(finish);
        self.latency_ms = latency_ms;
        self
    }
}

/// Read what a screen shows about the session, by the source's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "source", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReadData {
    /// The system prompt, its parts, and the tool definitions.
    Prompt,
    /// The request a `model.request` event recorded, encoded again and compared.
    Request {
        /// The event's `seq`.
        seq: u64,
    },
}

/// The answer to [`ReadData`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "source", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Data {
    Prompt { report: PromptReport },
    Request { request: StoredRequest },
}

/// A request read back from the log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StoredRequest {
    /// The `seq` of its `model.request` event.
    pub seq: u64,
    /// Whether `body` is, byte for byte, what was sent.
    pub verified: bool,
    /// The body, absent when it could not be verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Why it could not be verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What to do about that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl StoredRequest {
    /// The request at `seq`, whose bytes are the recorded ones.
    #[must_use]
    pub fn verified(seq: u64, body: impl Into<String>) -> Self {
        Self {
            seq,
            verified: true,
            body: Some(body.into()),
            reason: None,
            hint: None,
        }
    }

    /// The request at `seq`, which could not be rebuilt as it was sent.
    #[must_use]
    pub fn unverified(seq: u64, reason: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            seq,
            verified: false,
            body: None,
            reason: Some(reason.into()),
            hint: Some(hint.into()),
        }
    }
}

/// Say how much it counts from here on that this client is connected. One that goes from a
/// surface to something else leaves, as with [`Leave`], and stays connected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Present {
    #[serde(rename = "as")]
    pub client: ClientKind,
    /// Whether its owner has the session in view, which only a surface can say. A surface
    /// that never said has it in view.
    pub in_view: bool,
    /// What it means when the connection ends without a word. `session.on_disconnect` says
    /// so when this does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_lost: Option<OnLost>,
    /// Whether it goes on showing the session when its host has ended, and has it opened again
    /// when it is needed. A host with nothing to do stays for such a surface only while its
    /// owner has the session in view, and not when that surface is of another version of Servo.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reopens: bool,
    /// As in [`Hello`], for a client that becomes a surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<SurfaceEnv>,
}

impl Present {
    #[must_use]
    pub fn new(client: ClientKind, in_view: bool) -> Self {
        Self {
            client,
            in_view,
            on_lost: None,
            reopens: false,
            env: None,
        }
    }

    with_fields!(
        with_on_lost => on_lost: Option<OnLost>,
        with_reopens => reopens: bool,
        with_env => env: Option<SurfaceEnv>,
    );
}

/// What the end of a connection means when nobody said that it would end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OnLost {
    /// The same as [`Leave`].
    Detach,
}

/// Leave on purpose. A connection that ends without it is a lost terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Leave {
    /// Stop the work too: end the session as [`Stop`] does when nobody else has it open,
    /// and otherwise only interrupt its turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub end: bool,
}

impl Leave {
    #[must_use]
    pub fn with_end(mut self, end: bool) -> Self {
        self.end = end;
        self
    }
}

/// The answer to [`Leave`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Departed {
    /// Whether the session goes on without this client. With [`Leave::end`] it does where
    /// another surface has it.
    #[serde(default)]
    pub goes_on: bool,
}

impl Departed {
    #[must_use]
    pub fn new(goes_on: bool) -> Self {
        Self { goes_on }
    }
}

/// Stop everything and end the session's host. The session stays stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Stop {}

/// What a surface shows around the conversation.
///
/// The first one holds every group but `agents`, which follows as soon as they were
/// read. After that a group is sent whole when anything in it changed, and a group that
/// is absent has not changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct State {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<ActivityState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<GuardState>,
    /// What decides the session's commands. Absent for a host that cannot say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<PermissionReport>,
    /// The ids of the background jobs that are running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jobs: Option<Vec<String>>,
    /// The local ports that those jobs may listen on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<Vec<ServedPort>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<AgentsState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<Presentation>,
    /// The slash commands [`RunSlash`] can run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<SlashState>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<PromptState>,
    /// What the owner's widgets show, in the order in which they were turned on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widgets: Option<Vec<ShownWidget>>,
    /// How many clients are a person's screen, this one included if it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surfaces: Option<usize>,
}

impl State {
    with_fields!(
        with_session => session: Option<SessionState>,
        with_model => model: Option<ModelState>,
        with_activity => activity: Option<ActivityState>,
        with_guard => guard: Option<GuardState>,
        with_permissions => permissions: Option<PermissionReport>,
        with_jobs => jobs: Option<Vec<String>>,
        with_ports => ports: Option<Vec<ServedPort>>,
        with_agents => agents: Option<AgentsState>,
        with_display => display: Option<Presentation>,
        with_commands => commands: Option<Vec<SlashState>>,
        with_prompt => prompt: Option<PromptState>,
        with_widgets => widgets: Option<Vec<ShownWidget>>,
        with_surfaces => surfaces: Option<usize>,
    );

    /// Take over every group `change` holds.
    pub fn merge(&mut self, change: Self) {
        fn take<T>(kept: &mut Option<T>, new: Option<T>) {
            if new.is_some() {
                *kept = new;
            }
        }
        // Whole, so that a new group does not compile until it is taken over.
        let Self {
            session,
            model,
            activity,
            guard,
            permissions,
            jobs,
            ports,
            agents,
            display,
            commands,
            prompt,
            widgets,
            surfaces,
        } = change;
        take(&mut self.session, session);
        take(&mut self.model, model);
        take(&mut self.activity, activity);
        take(&mut self.guard, guard);
        take(&mut self.permissions, permissions);
        take(&mut self.jobs, jobs);
        take(&mut self.ports, ports);
        take(&mut self.agents, agents);
        take(&mut self.display, display);
        take(&mut self.commands, commands);
        take(&mut self.prompt, prompt);
        take(&mut self.widgets, widgets);
        take(&mut self.surfaces, surfaces);
    }

    /// The groups that differ from what `told` holds, or `None` when none does.
    #[must_use]
    pub fn changes_since(&self, told: &Self) -> Option<Self> {
        fn changed<T: Clone + PartialEq>(now: &Option<T>, told: &Option<T>) -> Option<T> {
            now.as_ref()
                .filter(|now| told.as_ref() != Some(*now))
                .cloned()
        }
        let change = Self {
            session: changed(&self.session, &told.session),
            model: changed(&self.model, &told.model),
            activity: changed(&self.activity, &told.activity),
            guard: changed(&self.guard, &told.guard),
            permissions: changed(&self.permissions, &told.permissions),
            jobs: changed(&self.jobs, &told.jobs),
            ports: changed(&self.ports, &told.ports),
            agents: changed(&self.agents, &told.agents),
            display: changed(&self.display, &told.display),
            commands: changed(&self.commands, &told.commands),
            prompt: changed(&self.prompt, &told.prompt),
            widgets: changed(&self.widgets, &told.widgets),
            surfaces: changed(&self.surfaces, &told.surfaces),
        };
        (change != Self::default()).then_some(change)
    }
}

/// A local port that a running job of the session may listen on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ServedPort {
    pub port: u16,
    pub job: String,
    /// The process that the job began with. What listens on the port belongs to it.
    pub pid: u32,
}

impl ServedPort {
    #[must_use]
    pub fn new(port: u16, job: impl Into<String>, pid: u32) -> Self {
        Self {
            port,
            job: job.into(),
            pid,
        }
    }
}

/// Which session this is, and where it works.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionState {
    pub id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The branch checked out in `cwd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The paths that a file a person attaches may not be read from. Nothing when the host
    /// cannot say, and then only files inside `cwd` may be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_denied: Option<Vec<PathBuf>>,
}

impl SessionState {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self {
            id,
            cwd: None,
            title: None,
            branch: None,
            read_denied: None,
        }
    }

    with_fields!(
        with_cwd => cwd: Option<PathBuf>,
        with_title => title: Option<String>,
        with_branch => branch: Option<String>,
        with_read_denied => read_denied: Option<Vec<PathBuf>>,
    );
}

/// The agents of the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AgentsState {
    /// How busy the tree the session belongs to is.
    pub load: AgentLoad,
    /// Every agent below the session, ended ones too, each one's own right after it.
    pub list: Vec<AgentInfo>,
}

impl AgentsState {
    #[must_use]
    pub fn new(load: AgentLoad, list: Vec<AgentInfo>) -> Self {
        Self { load, list }
    }
}

/// What the next turn asks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ModelState {
    /// The model, as `provider/model`.
    pub name: String,
    pub reasoning: ReasoningInfo,
    /// The model the owner chose, as `provider/model`, while it does not answer and `name` is a
    /// backup of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<String>,
}

impl ModelState {
    #[must_use]
    pub fn new(name: impl Into<String>, reasoning: ReasoningInfo) -> Self {
        Self {
            name: name.into(),
            reasoning,
            main: None,
        }
    }

    #[must_use]
    pub fn with_main(mut self, main: Option<String>) -> Self {
        self.main = main;
        self
    }
}

/// Whether the session is at work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Phase {
    Idle,
    Working,
    /// The session has ended and the connection closes next. One that closes with no
    /// `ended` before it has lost its host.
    Ended,
}

/// Whether the session is at work, since when, and how its last turn ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ActivityState {
    pub phase: Phase,
    /// When the turn that is running started, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_started_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn: Option<TurnEnd>,
    /// Whether its work is over and anything is left in it. Absent for a host that does
    /// not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<Standing>,
    /// The workflow that is running in it, when one is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<RunningWorkflow>,
}

impl ActivityState {
    #[must_use]
    pub fn new(phase: Phase, last_turn: Option<TurnEnd>) -> Self {
        Self {
            phase,
            turn_started_at_ms: None,
            last_turn,
            standing: None,
            workflow: None,
        }
    }

    with_fields!(
        with_turn_started_at_ms => turn_started_at_ms: Option<u64>,
        with_standing => standing: Option<Standing>,
        with_workflow => workflow: Option<RunningWorkflow>,
    );
}

/// How a turn ended. What it said is in its events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TurnEnd {
    pub turn_id: TurnId,
    pub reason: TurnReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<StoppedBy>,
}

impl From<&TurnOutcome> for TurnEnd {
    fn from(outcome: &TurnOutcome) -> Self {
        Self {
            turn_id: outcome.turn_id.clone(),
            reason: outcome.reason,
            stopped_by: outcome.stopped_by.clone(),
        }
    }
}

/// What confines the session's commands, and who approves an exception.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GuardState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxPosture>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals: Option<ApprovalReport>,
}

impl GuardState {
    #[must_use]
    pub fn new(sandbox: Option<SandboxPosture>, approvals: Option<ApprovalReport>) -> Self {
        Self { sandbox, approvals }
    }
}

/// One slash command, with what a surface needs before it runs it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SlashState {
    #[serde(flatten)]
    pub doc: CommandDoc,
    /// What it does, for the line that says so while it runs. A host from before there was
    /// one says nothing.
    #[serde(default)]
    pub activity: CommandActivity,
    /// Whether [`CancelSlash`] stops it.
    pub cancellable: bool,
    /// Whether the typed line is shown in the conversation.
    pub echoed: bool,
    /// Whether it opens a page or a list, changes to another session, or acts on the terminal
    /// itself, so that a surface without these has no use for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opens: bool,
}

impl SlashState {
    #[must_use]
    pub fn new(
        doc: CommandDoc,
        activity: CommandActivity,
        cancellable: bool,
        echoed: bool,
    ) -> Self {
        Self {
            doc,
            activity,
            cancellable,
            echoed,
            opens: false,
        }
    }

    #[must_use]
    pub fn with_opens(mut self, opens: bool) -> Self {
        self.opens = opens;
        self
    }
}

/// What plugins draw around the prompt field.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PromptState {
    /// The first status a plugin has to show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// The adornments that have something to draw, in registration order. Whatever
    /// moves in one is the client's to animate.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adornments: Vec<Adornment>,
}

impl PromptState {
    #[must_use]
    pub fn new(status: Option<String>, adornments: Vec<Adornment>) -> Self {
        Self { status, adornments }
    }
}

/// One drawn [`PromptAdornment`](crate::PromptAdornment).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Adornment {
    pub id: String,
    pub slot: PromptAdornmentSlot,
    pub order: i32,
    pub spans: Vec<PromptAdornmentSpan>,
    /// What waits for the owner until they open it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits: Option<Waiting>,
}

impl Adornment {
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        slot: PromptAdornmentSlot,
        order: i32,
        spans: Vec<PromptAdornmentSpan>,
    ) -> Self {
        Self {
            id: id.into(),
            slot,
            order,
            spans,
            waits: None,
        }
    }

    with_fields!(with_waits => waits: Option<Waiting>);
}

/// Show text in the conversation, for the slash command that is running.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Print {
    /// Markdown, or a plain line when `notice` is set.
    pub text: String,
    /// What kind of note it is, for one that is styled apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<NoticeKind>,
}

impl Print {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            notice: None,
        }
    }

    with_fields!(with_notice => notice: Option<NoticeKind>);
}

/// Show what the slash command that is running is busy with.
///
/// The line stands until a [`Print`] with the same `notice` or a warning takes its
/// place, and no longer than the command: the answer to [`RunSlash`] ends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Progress {
    pub notice: NoticeKind,
    pub text: String,
}

impl Progress {
    #[must_use]
    pub fn new(notice: NoticeKind, text: impl Into<String>) -> Self {
        Self {
            notice,
            text: text.into(),
        }
    }
}

/// Put `text` in the field the person types in, as if they had typed it, unless something is
/// in it. It comes once the command has succeeded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FillPrompt {
    pub text: String,
    /// Whether it counts as pasted, so that a `!`, a `/`, or an `@` in it is only a character.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pasted: bool,
}

impl FillPrompt {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            pasted: false,
        }
    }

    with_fields!(with_pasted => pasted: bool);
}

/// Show something apart from the conversation until the person closes it.
///
/// It comes once with neither `text` nor `error`, while the answer is out, and
/// again with one of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Aside {
    pub aside_id: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorEnvelope>,
}

impl Aside {
    /// The aside `aside_id`, with its answer still out.
    #[must_use]
    pub fn new(aside_id: u64, title: impl Into<String>) -> Self {
        Self {
            aside_id,
            title: title.into(),
            text: None,
            error: None,
        }
    }

    with_fields!(
        with_text => text: Option<String>,
        with_error => error: Option<ErrorEnvelope>,
    );
}

/// Show the models a slash command offers, and answer with the one the person chose.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PickModel {
    pub offers: ModelOffers,
}

impl PickModel {
    #[must_use]
    pub const fn new(offers: ModelOffers) -> Self {
        Self { offers }
    }
}

/// The model the person chose, or none when they backed out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ModelPicked {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<ModelPick>,
}

impl ModelPicked {
    #[must_use]
    pub const fn new(pick: Option<ModelPick>) -> Self {
        Self { pick }
    }
}

/// Lead the person through setting a provider up, for a slash command that offers its models
/// next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SetUpProvider {}

/// What the config calls the provider that was set up, or nothing when the person backed
/// out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProviderChosen {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl ProviderChosen {
    #[must_use]
    pub const fn new(name: Option<String>) -> Self {
        Self { name }
    }
}

/// Show a form that a slash command needs filled in, and answer with what the person made
/// of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FillIn {
    pub form: InputForm,
}

impl FillIn {
    #[must_use]
    pub const fn new(form: InputForm) -> Self {
        Self { form }
    }
}

/// Show the conversation of an agent, and answer once the person has gone back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ShowAgent {
    /// The agent's own session.
    pub agent: SessionId,
}

impl ShowAgent {
    #[must_use]
    pub const fn new(agent: SessionId) -> Self {
        Self { agent }
    }
}

/// Show a page, and answer once the person has closed it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ShowPage {
    /// What [`ReadDetail`] names it by while it is open.
    pub page_id: u64,
    pub title: String,
    pub content: ShownContent,
    /// Whether the command goes on while the page is up, and takes an [`ActOnPage`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
}

impl ShowPage {
    /// `page` as it is sent: a row says whether it has a detail, and the detail is
    /// read when the person opens the row.
    #[must_use]
    pub fn new(page_id: u64, page: &Page) -> Self {
        Self {
            page_id,
            title: page.title.clone(),
            content: ShownContent::new(&page.content),
            open: false,
        }
    }

    with_fields!(with_open => open: bool);
}

/// Show another page in place of one that is [`ShowPage::open`], or close that one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ChangePage {
    pub page_id: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// What it holds now. The command is done with the page when there is nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<ShownContent>,
}

impl ChangePage {
    /// `page`, sent as [`ShowPage`] sends one.
    #[must_use]
    pub fn new(page_id: u64, page: &Page) -> Self {
        Self {
            page_id,
            title: page.title.clone(),
            content: Some(ShownContent::new(&page.content)),
        }
    }

    #[must_use]
    pub fn close(page_id: u64) -> Self {
        Self {
            page_id,
            title: String::new(),
            content: None,
        }
    }
}

/// Say something on a page that is [`ShowPage::open`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SayOnPage {
    pub page_id: u64,
    pub text: String,
}

impl SayOnPage {
    #[must_use]
    pub fn new(page_id: u64, text: impl Into<String>) -> Self {
        Self {
            page_id,
            text: text.into(),
        }
    }
}

/// Ask something on a page that is [`ShowPage::open`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AskOnPage {
    pub page_id: u64,
    pub question: PageQuestion,
    /// Whether [`PreviewAnswer`] has something for what is typed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub previews: bool,
}

impl AskOnPage {
    #[must_use]
    pub fn new(page_id: u64, question: PageQuestion) -> Self {
        let field = question.field.as_ref();
        Self {
            page_id,
            previews: field.is_some_and(|field| field.preview.is_some()),
            question,
        }
    }
}

/// The answer to an [`AskOnPage`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PageAnswered {
    /// Nothing when the person went back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<PageAnswer>,
}

impl PageAnswered {
    #[must_use]
    pub fn new(answer: Option<PageAnswer>) -> Self {
        Self { answer }
    }
}

/// What a page holds, as [`PageContent`] does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ShownContent {
    Text {
        text: String,
    },
    Parts {
        parts: Vec<PagePart>,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<ShownRow>,
    },
    Browser {
        browser: Browser,
    },
    Diagram {
        diagram: Diagram,
    },
    Review {
        review: Box<QuestionReview>,
    },
}

impl ShownContent {
    fn new(content: &PageContent) -> Self {
        match content {
            PageContent::Text(text) => Self::Text { text: text.clone() },
            PageContent::Parts(parts) => Self::Parts {
                parts: parts.clone(),
            },
            PageContent::Table { columns, rows } => Self::Table {
                columns: columns.clone(),
                rows: rows
                    .iter()
                    .map(|row| ShownRow {
                        cells: row.cells.clone(),
                        has_detail: row.detail.is_some(),
                    })
                    .collect(),
            },
            PageContent::Browser { browser, .. } => Self::Browser {
                browser: browser.clone(),
            },
            PageContent::Diagram(diagram) => Self::Diagram {
                diagram: diagram.clone(),
            },
            PageContent::Review(review) => Self::Review {
                review: review.clone(),
            },
        }
    }
}

/// One row of a table page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ShownRow {
    pub cells: Vec<String>,
    /// Whether [`ReadDetail`] has something for it.
    #[serde(default)]
    pub has_detail: bool,
}

/// A part of one message that is too long for a line.
///
/// The parts of a message share an `id` and arrive in order, with other messages
/// between them. Joined, `data` is the message's JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Piece {
    /// The sender's number for the message.
    pub id: u64,
    pub data: String,
    /// Whether the message is whole now.
    #[serde(default)]
    pub last: bool,
}

impl Piece {
    #[must_use]
    pub fn new(id: u64, data: impl Into<String>, last: bool) -> Self {
        Self {
            id,
            data: data.into(),
            last,
        }
    }
}

#[cfg(test)]
mod tests;
