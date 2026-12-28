//! What an app and `servo rpc` say to each other.
//!
//! Protocol: `spec/tech/rpc.md`. One `servo rpc` serves a whole app over its standard input
//! and output, in the framing of the [session connection](super::connection). What is said
//! about one session keeps its name and shape from there, inside an [`InSession`].

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::connection::{Call, Running, Tell};
use crate::manager::WorktreeChoice;
use crate::protocol::{EmptyResult, PermissionMode, ReasoningEffort, SessionId, SessionMeta};
use crate::view::{BlockPage, ReadBlocks};
use crate::warning::Warning;

/// The version of this protocol, which is apart from that of the session connection. It moves
/// by the same rule: only when two sides that disagree could not work together.
pub const PROTOCOL: u32 = 1;

/// What comes before the name of a session's own method, in both directions.
pub const IN_SESSION: &str = "session.";

/// How many sessions a list has when it is not asked for another number.
pub const LIST_LIMIT: usize = 200;

macro_rules! methods {
    (
        calls { $($params:ty => $method:literal -> $reply:ty,)+ }
        tells_servo { $($bye:ty => $word:literal,)+ }
        tells_app { $($told:ty => $name:literal,)+ }
    ) => {
        $(impl Call for $params {
            const METHOD: &'static str = $method;
            type Reply = $reply;
        })+
        $(impl Tell for $bye {
            const METHOD: &'static str = $word;
        })+
        $(impl Tell for $told {
            const METHOD: &'static str = $name;
        })+

        /// Every method with the JSON Schema of what it carries and which side says it, for
        /// the committed contract snapshot.
        #[cfg(feature = "schema")]
        #[must_use]
        pub fn schemas() -> serde_json::Value {
            let mut generator = schemars::SchemaGenerator::default();
            let mut methods = serde_json::Map::new();
            $(methods.insert($method.to_owned(), serde_json::json!({
                "from": "app",
                "params": generator.subschema_for::<$params>(),
                "reply": generator.subschema_for::<$reply>(),
            }));)+
            $(methods.insert($word.to_owned(), serde_json::json!({
                "from": "app",
                "params": generator.subschema_for::<$bye>(),
            }));)+
            $(methods.insert($name.to_owned(), serde_json::json!({
                "from": "servo",
                "params": generator.subschema_for::<$told>(),
            }));)+
            // The method and its parameters are those of the session connection.
            methods.insert(format!("{IN_SESSION}*"), serde_json::json!({
                "from": "both",
                "params": generator.subschema_for::<InSession<serde_json::Value>>(),
            }));
            serde_json::json!({
                "protocol": PROTOCOL,
                "methods": methods,
                "error": generator.subschema_for::<crate::protocol::RpcError>(),
                "$defs": generator.take_definitions(true),
            })
        }
    };
}

methods! {
    calls {
        Hello => "hello" -> Welcome,
        ListSessions => "sessions.list" -> SessionList,
        WatchSessions => "sessions.watch" -> RunningSessions,
        ReadSession => "sessions.read" -> BlockPage,
        OpenSession => "sessions.open" -> Opening,
        CloseSession => "sessions.close" -> EmptyResult,
        StopSession => "sessions.stop" -> EmptyResult,
    }
    tells_servo {
        Bye => "bye",
    }
    tells_app {
        SessionsChanged => "sessions.changed",
        SessionMoved => "sessions.moved",
        SessionEnded => "sessions.ended",
    }
}

/// A message of a session, or to it: the parameters are those of the method in the session
/// connection that [`IN_SESSION`] stands in front of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InSession<T> {
    /// Which session, as [`OpenedSession::handle`] names it.
    pub handle: String,
    pub params: T,
}

impl<T> InSession<T> {
    #[must_use]
    pub fn new(handle: impl Into<String>, params: T) -> Self {
        Self {
            handle: handle.into(),
            params,
        }
    }
}

/// The first call of an app. Nothing else is answered before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Hello {
    /// The [`PROTOCOL`] the app speaks.
    pub protocol: u32,
    pub client: App,
}

impl Hello {
    /// An app of this build's protocol.
    #[must_use]
    pub fn new(client: App) -> Self {
        Self {
            protocol: PROTOCOL,
            client,
        }
    }

    with_fields!(with_protocol => protocol: u32);
}

/// Which app it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct App {
    pub name: String,
    pub version: String,
}

impl App {
    #[must_use]
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
        }
    }
}

/// The answer to [`Hello`], whatever protocol the app speaks. When it is not this one,
/// nothing else is answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Welcome {
    pub protocol: u32,
    /// The Servo version.
    pub version: String,
    /// The folder of Servo's files on the machine it runs on.
    pub home: PathBuf,
}

impl Welcome {
    #[must_use]
    pub fn new(version: impl Into<String>, home: PathBuf) -> Self {
        Self {
            protocol: PROTOCOL,
            version: version.into(),
            home,
        }
    }
}

/// The app goes on purpose: the end of its input after this leaves every session as
/// [`CloseSession`] does. Without it, each session takes it for a lost terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Bye {}

/// The stored sessions, newest first. An agent's is found through the session that started it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListSessions {
    /// Only those of the checkout that this folder is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// The archived ones, in place of the others.
    #[serde(default)]
    pub archived: bool,
    /// Those that come after this one, which is the last of the page before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<SessionId>,
    /// How many at most, [`LIST_LIMIT`] when it is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl ListSessions {
    with_fields!(
        with_cwd => cwd: Option<PathBuf>,
        with_archived => archived: bool,
        with_after => after: Option<SessionId>,
        with_limit => limit: Option<usize>,
    );
}

/// One page of the stored sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionList {
    pub sessions: Vec<SessionRow>,
    /// Whether others come after these.
    pub more: bool,
    /// What there is to say of sessions that could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
}

impl SessionList {
    #[must_use]
    pub fn new(sessions: Vec<SessionRow>, more: bool) -> Self {
        Self {
            sessions,
            more,
            warnings: Vec::new(),
        }
    }

    with_fields!(with_warnings => warnings: Vec<Warning>);
}

/// A stored session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionRow {
    #[serde(flatten)]
    pub meta: SessionMeta,
    /// The branch that its folder is on now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// What it does, when it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<Now>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
}

impl SessionRow {
    #[must_use]
    pub fn new(meta: SessionMeta) -> Self {
        Self {
            meta,
            branch: None,
            running: None,
            archived: false,
        }
    }

    with_fields!(
        with_branch => branch: Option<String>,
        with_running => running: Option<Now>,
        with_archived => archived: bool,
    );
}

/// What a running session does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Now {
    pub state: RunState,
    /// When `state` became what it is, as RFC 3339 UTC.
    pub since: String,
    /// What it does or waits for, in a line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// How many of its agents are at work.
    pub agents: u32,
    /// How many surfaces show it.
    pub surfaces: u32,
    /// The last thing its owner should hear of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<LastEvent>,
}

impl Now {
    #[must_use]
    pub fn new(state: RunState, since: impl Into<String>) -> Self {
        Self {
            state,
            since: since.into(),
            line: None,
            agents: 0,
            surfaces: 0,
            event: None,
        }
    }

    with_fields!(
        with_line => line: Option<String>,
        with_agents => agents: u32,
        with_surfaces => surfaces: u32,
        with_event => event: Option<LastEvent>,
    );
}

/// Whether a running session is at work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RunState {
    Working,
    /// Something waits for the owner's answer.
    NeedsYou,
    Idle,
}

/// Something that the owner of a session should hear of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LastEvent {
    /// When it happened, as RFC 3339 UTC.
    pub at: String,
    pub kind: LastEventKind,
    pub line: String,
}

impl LastEvent {
    #[must_use]
    pub fn new(at: impl Into<String>, kind: LastEventKind, line: impl Into<String>) -> Self {
        Self {
            at: at.into(),
            kind,
            line: line.into(),
        }
    }
}

/// What kind of thing happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LastEventKind {
    NeedsYou,
    Error,
    Finished,
}

/// Be told of the sessions that run, from now on: the answer is those that do, and
/// [`SessionsChanged`] follows each change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WatchSessions {}

/// The sessions that run. One that nobody has written in yet is not among them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunningSessions {
    pub sessions: Vec<RunningRow>,
}

impl RunningSessions {
    #[must_use]
    pub fn new(sessions: Vec<RunningRow>) -> Self {
        Self { sessions }
    }
}

/// A session that runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunningRow {
    pub id: SessionId,
    /// The folder it works in.
    pub cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub running: Now,
}

impl RunningRow {
    #[must_use]
    pub fn new(id: SessionId, cwd: PathBuf, title: Option<String>, running: Now) -> Self {
        Self {
            id,
            cwd,
            title,
            running,
        }
    }
}

/// What changed among the sessions that run, after [`WatchSessions`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionsChanged {
    /// Each that is new or does something else, as it is now.
    pub changed: Vec<RunningRow>,
    /// Those that run no longer.
    pub removed: Vec<SessionId>,
}

impl SessionsChanged {
    #[must_use]
    pub fn new(changed: Vec<RunningRow>, removed: Vec<SessionId>) -> Self {
        Self { changed, removed }
    }
}

/// Open a session, in the host it has or in a new one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OpenSession {
    #[serde(flatten)]
    pub which: Which,
    /// How much it counts that this app has it open.
    #[serde(default, rename = "as")]
    pub shown: Shown,
    /// The replies to what the last answer said it [needs](Need).
    #[serde(default)]
    pub answers: Answers,
}

impl OpenSession {
    #[must_use]
    pub fn new(which: Which) -> Self {
        Self {
            which,
            shown: Shown::default(),
            answers: Answers::default(),
        }
    }

    with_fields!(
        with_shown => shown: Shown,
        with_answers => answers: Answers,
    );
}

/// The session to open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Which {
    /// One that is stored.
    Id(SessionId),
    New(NewSession),
}

/// A session that is to be made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NewSession {
    /// The folder it works in.
    pub cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PermissionMode>,
    #[serde(default)]
    pub worktree: WorktreeChoice,
}

impl NewSession {
    #[must_use]
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            model: None,
            effort: None,
            mode: None,
            worktree: WorktreeChoice::default(),
        }
    }

    with_fields!(
        with_model => model: Option<String>,
        with_effort => effort: Option<ReasoningEffort>,
        with_mode => mode: Option<PermissionMode>,
        with_worktree => worktree: WorktreeChoice,
    );
}

/// How a session is shown in an app.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Shown {
    /// Its owner is there.
    #[default]
    Surface,
    /// Nobody is said to be there, as for an answer from a notification.
    Preview,
}

/// Replies to what opening a session needed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Answers {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<TrustAnswer>,
    /// Whether to end a host that is too old to talk to.
    #[serde(default)]
    pub stop_old: bool,
}

impl Answers {
    with_fields!(
        with_trust => trust: Option<TrustAnswer>,
        with_stop_old => stop_old: bool,
    );
}

/// Whether the owner trusts a project as they were shown it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TrustAnswer {
    pub accept: bool,
    /// The [`TrustNeed::digest`] that was asked about. With another one it is asked again.
    pub digest: String,
}

impl TrustAnswer {
    #[must_use]
    pub fn new(accept: bool, digest: impl Into<String>) -> Self {
        Self {
            accept,
            digest: digest.into(),
        }
    }
}

/// What came of [`OpenSession`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Opening {
    Opened(OpenedSession),
    /// Nothing was opened. The app asks its owner, and then opens it again with the reply in
    /// [`OpenSession::answers`].
    Needs(Need),
}

/// A session that is open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OpenedSession {
    /// What names it from here on. Unlike its ID, it stays when the session moves.
    pub handle: String,
    pub id: SessionId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
    /// What else there is to say of how it opened, such as which worktree it got.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl OpenedSession {
    #[must_use]
    pub fn new(handle: impl Into<String>, id: SessionId) -> Self {
        Self {
            handle: handle.into(),
            id,
            warnings: Vec::new(),
            notes: Vec::new(),
        }
    }

    with_fields!(
        with_warnings => warnings: Vec<Warning>,
        with_notes => notes: Vec<String>,
    );
}

/// What has to be settled before a session can be opened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Need {
    /// Its project is not trusted.
    Trust(TrustNeed),
    /// No model is configured.
    Provider,
    /// Its host is of a Servo that this one cannot talk to.
    StopOld(OldHost),
    /// A process that is no host has it, such as `servo run`.
    Locked(Holder),
}

/// The project that the owner is asked to trust.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TrustNeed {
    pub root: PathBuf,
    /// Why one that seems trusted is not, such as a worktree with other files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The files that trust covers, from the root.
    pub files: Vec<String>,
    /// The keys of its config that need trust.
    pub keys: Vec<String>,
    /// Whether the session is opened without the project's config when the owner declines, as
    /// their config says. Otherwise it is not opened.
    pub opens_without: bool,
    /// What names all of it as it is now.
    pub digest: String,
}

impl TrustNeed {
    #[must_use]
    pub fn new(root: PathBuf, digest: impl Into<String>) -> Self {
        Self {
            root,
            why: None,
            files: Vec::new(),
            keys: Vec::new(),
            opens_without: false,
            digest: digest.into(),
        }
    }

    with_fields!(
        with_why => why: Option<String>,
        with_files => files: Vec<String>,
        with_keys => keys: Vec<String>,
        with_opens_without => opens_without: bool,
    );
}

/// A host of another version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OldHost {
    pub version: String,
    /// What ending it would interrupt.
    pub running: Running,
}

impl OldHost {
    #[must_use]
    pub fn new(version: impl Into<String>, running: Running) -> Self {
        Self {
            version: version.into(),
            running,
        }
    }
}

/// The process that has a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Holder {
    /// Nothing when it has not said which it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

impl Holder {
    #[must_use]
    pub fn new(pid: Option<u32>) -> Self {
        Self { pid }
    }
}

/// Let go of a session, which goes on without this app. Its handle is good for nothing after.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CloseSession {
    pub handle: String,
}

impl CloseSession {
    #[must_use]
    pub fn new(handle: impl Into<String>) -> Self {
        Self {
            handle: handle.into(),
        }
    }
}

/// Read the conversation of a session from its log, as [blocks](crate::view). Nothing is started
/// or run for it, so the folder of the session needs no trust.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadSession {
    pub id: SessionId,
    #[serde(flatten)]
    pub blocks: ReadBlocks,
}

impl ReadSession {
    #[must_use]
    pub fn new(id: SessionId, blocks: ReadBlocks) -> Self {
        Self { id, blocks }
    }
}

/// End a session that runs, whether or not this app has it open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StopSession {
    pub id: SessionId,
}

impl StopSession {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self { id }
    }
}

/// An open session goes on as another, in another folder: a new one that got a worktree for
/// its first message. The handle is now the other's, and the app joins it anew.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionMoved {
    pub handle: String,
    pub id: SessionId,
    /// Nothing for a folder whose name is not UTF-8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl SessionMoved {
    #[must_use]
    pub fn new(handle: impl Into<String>, id: SessionId, cwd: Option<PathBuf>) -> Self {
        Self {
            handle: handle.into(),
            id,
            cwd,
        }
    }
}

/// An open session is over, or its host is gone. Its handle is good for nothing after.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionEnded {
    pub handle: String,
    pub how: Ending,
    /// What went wrong, when something did and is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Warning>,
}

impl SessionEnded {
    #[must_use]
    pub fn new(handle: impl Into<String>, how: Ending) -> Self {
        Self {
            handle: handle.into(),
            how,
            problem: None,
        }
    }

    with_fields!(with_problem => problem: Option<Warning>);
}

/// How a session that was open came to an end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Ending {
    /// It ended in order: somebody stopped it, or there was nothing left for it to do.
    Ended,
    /// Its host was lost.
    Crashed,
}
