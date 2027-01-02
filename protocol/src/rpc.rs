//! What an app and `servo rpc` say to each other.
//!
//! Protocol: `spec/tech/rpc.md`. One `servo rpc` serves a whole app over its standard input
//! and output, in the framing of the [session connection](super::connection). What is said
//! about one session keeps its name and shape from there, inside an [`InSession`].

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[cfg(feature = "schema")]
use super::connection::Piece;
use super::connection::{
    BlobPart, Call, CommandChanges, DetailText, FoundRows, GivenServer, OnLost, ReadBlob, Running,
    Tell,
};
use crate::Completions;
use crate::HistoryPage;
use crate::admin::ConfigChange;
use crate::changes::{ChangeSet, ChangedFile, FileDiff};
use crate::library::{Deleted, Deletion, UsageReport};
use crate::offers::ModelOffers;
use crate::presentation::{ForkChanges, WorktreeChoice};
use crate::providers::{
    ConfiguredProvider, ProviderAdded, ProviderChecked, ProviderChoices, ProviderRemoved,
    ProviderSetup, ReviewerChoices, SetupKey,
};
use crate::storage::{StorageReport, TrimReport, TrimRequest};
use crate::view::{BlockPage, ReadBlocks};
use crate::warning::Warning;
use crate::{EmptyResult, PermissionMode, ReasoningEffort, SessionId, SessionMeta};

mod agents;
mod attention;
mod automations;
mod branches;
mod browser;
mod described;
mod github;
mod inspecting;
mod library;
mod mcp;
mod memories;
mod named;
mod packages;
mod pulls;
mod reflection;
mod scripts;
mod settings;
mod skills;
mod themes;
mod voice;
mod widgets;
mod workflows;
mod workspaces;

pub use agents::{
    AgentText, AgentWritten, DefinedAgent, DefinedAgents, DefinedProgram, DeleteAgent, ListAgents,
    ReadAgent, WriteAgent,
};
pub use attention::{Attention, ReadAttention};
pub use automations::{
    AutomationCreated, AutomationDay, AutomationDetail, AutomationFound, AutomationLimits,
    AutomationNews, AutomationOf, AutomationOffer, AutomationOutcome, AutomationRan,
    AutomationScript, AutomationStart, AutomationTrial, AutomationTrigger, AutomationTurnedOn,
    AutomationWork, CreateAutomation, ListAutomations, LookAtAutomation, NewAutomationEvent,
    NewAutomationStart, OwnAutomation, OwnAutomationState, OwnAutomations, ReadAutomation,
    ReadAutomationNews, ReadAutomationOf, RemoveAutomation, RunAutomation, TestAutomation,
    TurnOffAutomation, TurnOnAutomation,
};
pub use branches::{
    BranchRow, Branches, ListBranches, MoveToWorktree, MovedToWorktree, ReadUncommitted,
    ReadUncommittedFile, SwitchBranch, WorktreeRow,
};
pub use browser::{
    AdmitBrowser, BrowserAdmitted, BrowserConfigSite, BrowserProject, BrowserProjects,
    BrowserRefusal, BrowserRefused, BrowserSite, BrowserTab, BrowserTabs, ClearBrowser,
    ForgetBrowserSite, JobPort, KeepBrowserTabs, LendBrowser, ReadBrowserProjects, ReadBrowserTabs,
    TakeDownload, TakenDownload,
};
pub use described::{
    DescribedAgent, DescribedHook, DescribedMemory, DescribedSearch, DescribedShell,
    DescribedSubagent, DescribedTool, DescribedWeb, SecretKey,
};
pub use github::{
    CancelGitHubSignIn, GitHubCode, GitHubSignInProblem, GitHubSignedIn, GitHubStanding, GitHubVia,
    ReadGitHub, SignInToGitHub, SignOutOfGitHub,
};
pub use inspecting::{CloseRecords, FindRecords, OpenRecords, ReadRecords, RecordsOpened};
pub use library::{
    ArchiveSession, CardChanges, CardFrom, CardText, DeleteSession, ExportSession, ForkAnswer,
    ForkSession, ForkTaken, FoundRow, FoundSessions, KeepSession, NewFork, PinSession, ReadCard,
    ReadDeletion, ReadForkChanges, ReadForkFile, RenameSession, SearchSessions, SeeSession,
    SessionCard, SessionExported, SessionMarked, SessionRenamed, StartFromPull, TakeFork,
    UntakeFork,
};
pub use mcp::{
    CancelMcpSignIn, CheckMcpServer, ListMcpServers, McpArgument, McpCheckState, McpChecked,
    McpPrompt, McpResource, McpServerInfo, McpServerRemoved, McpServerState, McpServers,
    McpSignInPage, McpSignedIn, McpTool, RemoveMcpServer, SaveMcpServer, SignInToMcp, SignOutOfMcp,
};
pub use memories::{
    ChangeMemory, ListMemories, MemoryAuthor, MemoryTo, OwnMemories, OwnMemory, WaitingMemory,
};
pub use named::{FindNamed, FoundNamed, Named, NamedBranch, NamedChange, NamedCommit, NamedThing};
pub use packages::{
    ApprovePackage, ChangePackage, FindPackage, FindPackageUpdate, InstalledPackages, ListPackages,
    PackageFinding, PackageUpdateFinding, RemovePackage, SeenPackage, SeenPackageUpdate,
};
pub use pulls::{
    ChangePull, CheckLog, CheckState, ClosedIssue, CommentPlace, Face, ListOpenPulls,
    ListPullChoices, NewPullText, OpenPull, OpenPulls, Pull, PullAnswer, PullArtifact, PullCheck,
    PullChecks, PullChoices, PullComment, PullCommit, PullFile, PullFileState, PullLabel,
    PullLeftOut, PullReview, PullText, ReadCheckLog, ReadFace, ReadPull, RerunCheck, ReviewState,
};
pub use reflection::{
    DecideSuggestion, LearnedChange, LearnedMemory, PullSuggestions, ReadReflection,
    ReadSuggestion, ReflectionReport, ReflectionSettings, ReviewSuggestion, SessionRead, Suggested,
    SuggestionDecided, SuggestionDecision, SuggestionDetail, SuggestionEdit, SuggestionEvidence,
    SuggestionKind, SuggestionMade, SuggestionPlace, SuggestionPlaces, SuggestionPull,
    SuggestionState,
};
pub use scripts::{AddressTried, ListScripts, NewScript, Script, Scripts, SetScript, TryAddress};
pub use settings::{
    AddPrompt, AppSettings, Changelog, CheckStatus, DoctorCheck, DoctorReport, ListPrompts,
    ListSettings, Prompts, ReadAppSettings, ReadChangelog, ReadStorage, ReadUsage, ReleaseNote,
    ReleaseNotes, RunDoctor, SetSetting, Settings, UnsetSetting,
};
pub use skills::{
    DefinedSkill, DefinedSkills, DeleteSkill, ListSkills, ReadSkill, SkillStarts, SkillText,
    SkillWritten, WriteSkill,
};
pub use themes::{ListThemes, ThemeColors, ThemeFiles};
pub use voice::{
    CancelVoice, InstallVoice, ReadVoice, RemoveVoice, StartVoice, StopVoice, VoiceEnded,
    VoiceFile, VoiceFiles, VoiceLevel, VoiceProgress, VoiceReady, VoiceState, VoiceText,
    VoiceWarned,
};
pub use widgets::{
    ListWidgets, LookAtWidget, OwnWidget, OwnWidgetState, OwnWidgets, RemoveWidget, SetWidget,
    TurnOnWidget, WidgetOffer,
};
pub use workflows::{
    ListWorkflows, OwnWorkflow, OwnWorkflows, ReadWorkflow, WorkflowDetail, WorkflowFile,
    WorkflowRan,
};
pub use workspaces::{
    AttachFile, BranchPull, BranchPulls, ContentKind, CreateWorkspace, EntryKind, FileContent,
    FileEntry, FileList, FileToAttach, FilesChanged, FindFiles, FindReferences, FolderList,
    FolderRoot, FoundFiles, ListFiles, ListFolders, ListPulls, ListWorkspaces, ListedFolder,
    NoPulls, OpenFolder, PullState, ReadFile, SetWorkspace, WatchFiles, Workspace, Workspaces,
    WorkspacesChanged, WriteFile, WrittenFile,
};

/// The version of this protocol, which is apart from that of the session connection. It moves
/// by the same rule: only when two sides that disagree could not work together.
pub const PROTOCOL: u32 = 1;

/// What comes before the name of a session's own method, in both directions.
pub const IN_SESSION: &str = "session.";

/// How many sessions a list has when it is not asked for another number.
pub const LIST_LIMIT: usize = 200;

macro_rules! methods {
    (
        calls { $($params:ty => $method:literal $(holds_a_key = $holds:literal)? -> $reply:ty,)+ }
        tells_servo { $($bye:ty => $word:literal,)+ }
        tells_app { $($told:ty => $name:literal,)+ }
    ) => {
        $(impl Call for $params {
            const METHOD: &'static str = $method;
            type Reply = $reply;
            $(const HOLDS_A_KEY: bool = $holds;)?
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
            methods.insert(Piece::METHOD.to_owned(), serde_json::json!({
                "from": "both",
                "params": generator.subschema_for::<Piece>(),
            }));
            // The method and its parameters are those of the session connection.
            methods.insert(format!("{IN_SESSION}*"), serde_json::json!({
                "from": "both",
                "params": generator.subschema_for::<InSession<serde_json::Value>>(),
            }));
            serde_json::json!({
                "protocol": PROTOCOL,
                "methods": methods,
                "error": generator.subschema_for::<crate::RpcError>(),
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
        ReadEvents => "sessions.events" -> HistoryPage,
        ReadSessionBlob => "sessions.blob" -> BlobPart,
        ReadSessionChanges => "sessions.changes" -> CommandChanges,
        ReadSessionFile => "sessions.file_changes" -> FileDiff,
        OpenSession => "sessions.open" holds_a_key = true -> Opening,
        PresentSession => "sessions.present" -> EmptyResult,
        TellOwner => "sessions.tell" -> EmptyResult,
        CloseSession => "sessions.close" -> EmptyResult,
        StopSession => "sessions.stop" -> EmptyResult,
        SearchSessions => "sessions.search" -> FoundSessions,
        RenameSession => "sessions.rename" -> SessionRenamed,
        SeeSession => "sessions.seen" -> EmptyResult,
        KeepSession => "sessions.keep" -> SessionMarked,
        ArchiveSession => "sessions.archive" -> SessionMarked,
        PinSession => "sessions.pin" -> EmptyResult,
        StartFromPull => "sessions.started_from" -> EmptyResult,
        ReadCard => "sessions.card" -> SessionCard,
        ReadDeletion => "sessions.deletion" -> Deletion,
        DeleteSession => "sessions.delete" -> Deleted,
        MakeProject => "sessions.make_project" -> EmptyResult,
        MoveToWorktree => "sessions.move_to_worktree" -> MovedToWorktree,
        ExportSession => "sessions.export" -> SessionExported,
        ForkSession => "sessions.fork" -> ForkAnswer,
        ReadForkChanges => "sessions.fork_changes" -> ForkChanges,
        ReadForkFile => "sessions.fork_file" -> FileDiff,
        TakeFork => "sessions.take" -> ForkTaken,
        UntakeFork => "sessions.untake" -> ForkTaken,
        ListProviders => "providers.list" -> ProviderList,
        ListChoices => "providers.presets" -> ProviderChoices,
        CheckProvider => "providers.check" holds_a_key = true -> ProviderChecked,
        AddProvider => "providers.add" holds_a_key = true -> ProviderAdded,
        SetProviderKey => "providers.set_key" holds_a_key = true -> ProviderChecked,
        ListReviewers => "providers.reviewers" holds_a_key = true -> ReviewerChoices,
        RemoveProvider => "providers.remove" -> ProviderRemoved,
        TestProvider => "providers.test" -> ProviderTested,
        ListModels => "models.list" -> ModelOffers,
        SetDefaultModel => "models.set_default" -> DefaultModelSet,
        ListWorkspaces => "workspaces.list" -> Workspaces,
        SetWorkspace => "workspaces.set" -> EmptyResult,
        CreateWorkspace => "workspaces.create" -> FolderRoot,
        ListPulls => "workspaces.pulls" -> BranchPulls,
        ListBranches => "workspaces.branches" -> Branches,
        SwitchBranch => "workspaces.switch" -> Branches,
        FindNamed => "workspaces.named" -> FoundNamed,
        ReadUncommitted => "workspaces.changes" -> ChangeSet,
        ReadUncommittedFile => "workspaces.file_changes" -> FileDiff,
        ListOpenPulls => "pulls.list" -> OpenPulls,
        ReadPull => "pulls.read" -> PullAnswer,
        ListPullChoices => "pulls.choices" -> PullChoices,
        ChangePull => "pulls.change" -> EmptyResult,
        ReadCheckLog => "pulls.log" -> CheckLog,
        ReadFace => "pulls.face" -> Face,
        RerunCheck => "pulls.rerun" -> EmptyResult,
        FindReferences => "workspaces.references" -> Completions,
        ReadGitHub => "github.status" -> GitHubStanding,
        SignInToGitHub => "github.sign_in" -> GitHubCode,
        CancelGitHubSignIn => "github.cancel" -> EmptyResult,
        SignOutOfGitHub => "github.sign_out" -> EmptyResult,
        ListFolders => "folders.list" -> FolderList,
        OpenFolder => "folders.open" -> FolderRoot,
        TrustFolder => "folders.trust" -> FolderTrust,
        ListFiles => "files.list" -> FileList,
        FindFiles => "files.find" -> FoundFiles,
        ReadFile => "files.read" -> FileContent,
        WriteFile => "files.write" -> WrittenFile,
        AttachFile => "files.attach" -> FileToAttach,
        WatchFiles => "files.watch" -> EmptyResult,
        ListScripts => "scripts.list" -> Scripts,
        SetScript => "scripts.set" -> EmptyResult,
        TryAddress => "scripts.try" -> AddressTried,
        ListSettings => "config.list" -> Settings,
        ReadAppSettings => "config.app" -> AppSettings,
        SetSetting => "config.set" -> ConfigChange,
        UnsetSetting => "config.unset" -> ConfigChange,
        ListPrompts => "prompts.list" -> Prompts,
        AddPrompt => "prompts.add" -> EmptyResult,
        ReadUsage => "usage" -> UsageReport,
        ReadStorage => "storage" -> StorageReport,
        TrimRequest => "storage.trim" -> TrimReport,
        RunDoctor => "doctor" -> DoctorReport,
        ReadChangelog => "changelog" -> Changelog,
        OpenRecords => "inspect.open" -> RecordsOpened,
        ReadRecords => "inspect.read" -> DetailText,
        FindRecords => "inspect.find" -> FoundRows,
        CloseRecords => "inspect.close" -> EmptyResult,
        ReadVoice => "voice.status" -> VoiceState,
        InstallVoice => "voice.install" -> EmptyResult,
        RemoveVoice => "voice.remove" -> EmptyResult,
        StartVoice => "voice.start" -> EmptyResult,
        StopVoice => "voice.stop" -> EmptyResult,
        CancelVoice => "voice.cancel" -> EmptyResult,
        AdmitBrowser => "browser.proxy" -> BrowserAdmitted,
        ReadBrowserTabs => "browser.tabs" -> BrowserTabs,
        KeepBrowserTabs => "browser.keep" -> EmptyResult,
        TakeDownload => "browser.take" -> TakenDownload,
        LendBrowser => "browser.lend" -> EmptyResult,
        ReadBrowserProjects => "browser.projects" -> BrowserProjects,
        ForgetBrowserSite => "browser.forget" -> EmptyResult,
        ClearBrowser => "browser.clear" -> EmptyResult,
        ListAgents => "agents.list" -> DefinedAgents,
        ReadAgent => "agents.read" -> AgentText,
        WriteAgent => "agents.write" -> AgentWritten,
        DeleteAgent => "agents.delete" -> EmptyResult,
        ListSkills => "skills.list" -> DefinedSkills,
        ReadSkill => "skills.read" -> SkillText,
        WriteSkill => "skills.write" -> SkillWritten,
        DeleteSkill => "skills.delete" -> EmptyResult,
        ListThemes => "themes.list" -> ThemeFiles,
        ListPackages => "packages.list" -> InstalledPackages,
        FindPackage => "packages.find" -> PackageFinding,
        FindPackageUpdate => "packages.find_update" -> PackageUpdateFinding,
        ApprovePackage => "packages.approve" -> EmptyResult,
        ChangePackage => "packages.set" -> EmptyResult,
        RemovePackage => "packages.remove" -> EmptyResult,
        ListMcpServers => "mcp.list" -> McpServers,
        CheckMcpServer => "mcp.check" holds_a_key = true -> McpChecked,
        SaveMcpServer => "mcp.save" holds_a_key = true -> ConfigChange,
        RemoveMcpServer => "mcp.remove" -> McpServerRemoved,
        SignInToMcp => "mcp.sign_in" -> McpSignInPage,
        CancelMcpSignIn => "mcp.cancel" -> EmptyResult,
        SignOutOfMcp => "mcp.sign_out" -> EmptyResult,
        ReadAttention => "attention.read" -> Attention,
        ReadAutomationNews => "automations.news" -> AutomationNews,
        ListAutomations => "automations.list" -> OwnAutomations,
        ReadAutomation => "automations.read" -> AutomationDetail,
        ReadAutomationOf => "automations.of" -> AutomationOf,
        LookAtAutomation => "automations.look" -> AutomationOffer,
        TurnOnAutomation => "automations.turn_on" -> AutomationTurnedOn,
        TurnOffAutomation => "automations.turn_off" -> EmptyResult,
        RunAutomation => "automations.run" -> AutomationStart,
        TestAutomation => "automations.test" -> AutomationTrial,
        RemoveAutomation => "automations.remove" -> EmptyResult,
        CreateAutomation => "automations.create" -> AutomationCreated,
        ListWorkflows => "workflows.list" -> OwnWorkflows,
        ReadWorkflow => "workflows.read" -> WorkflowDetail,
        ListMemories => "memories.list" -> OwnMemories,
        ChangeMemory => "memories.change" -> EmptyResult,
        ReadReflection => "reflection.read" -> ReflectionReport,
        ReadSuggestion => "reflection.suggestion" -> SuggestionDetail,
        DecideSuggestion => "reflection.decide" -> SuggestionDecided,
        PullSuggestions => "reflection.pull" -> SuggestionPull,
        ReviewSuggestion => "reflection.review" -> EmptyResult,
        ListWidgets => "widgets.list" -> OwnWidgets,
        LookAtWidget => "widgets.look" -> WidgetOffer,
        TurnOnWidget => "widgets.turn_on" -> EmptyResult,
        SetWidget => "widgets.set" -> EmptyResult,
        RemoveWidget => "widgets.remove" -> EmptyResult,
    }
    tells_servo {
        Bye => "bye",
    }
    tells_app {
        SessionsChanged => "sessions.changed",
        SessionMoved => "sessions.moved",
        SessionEnded => "sessions.ended",
        WorkspacesChanged => "workspaces.changed",
        FilesChanged => "files.changed",
        GitHubSignedIn => "github.signed_in",
        McpSignedIn => "mcp.signed_in",
        BrowserRefused => "browser.refused",
        VoiceProgress => "voice.progress",
        VoiceText => "voice.text",
        VoiceLevel => "voice.level",
        VoiceWarned => "voice.warning",
        VoiceEnded => "voice.ended",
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
    /// Whether the person who uses it is at this machine, so that its microphone is theirs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local_voice: bool,
    /// Whether it draws what the owner's widgets show. None runs for an app that does not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub widgets: bool,
}

impl Hello {
    /// An app of this build's protocol.
    #[must_use]
    pub fn new(client: App) -> Self {
        Self {
            protocol: PROTOCOL,
            client,
            local_voice: false,
            widgets: false,
        }
    }

    with_fields!(
        with_protocol => protocol: u32,
        with_local_voice => local_voice: bool,
        with_widgets => widgets: bool,
    );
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
    /// The home folder of whoever it runs for, which `~` stands for, when it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_home: Option<PathBuf>,
    /// The [`PROTOCOL`](super::connection::PROTOCOL) of the session connection, whose messages
    /// it passes on. A Servo from before this said it leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_protocol: Option<u32>,
}

impl Welcome {
    #[must_use]
    pub fn new(version: impl Into<String>, home: PathBuf) -> Self {
        Self {
            protocol: PROTOCOL,
            version: version.into(),
            home,
            user_home: None,
            session_protocol: Some(super::connection::PROTOCOL),
        }
    }

    with_fields!(
        with_user_home => user_home: Option<PathBuf>,
        with_session_protocol => session_protocol: Option<u32>,
    );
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
    /// The project it is part of: the main checkout of its repository, or its folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<PathBuf>,
    /// The branch that its folder is on now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The branches that hold its work, the last one last: that of the pull request it was
    /// started from, and those that it or an agent of it committed to, pushed, or opened a
    /// pull request for. Their pull requests are the session's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worked: Vec<String>,
    /// What it does, when it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<Now>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    /// Whether the owner keeps its files from every cleanup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept: bool,
    /// Whether lists show it first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// What its work came to while nobody looked, until the owner has seen it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<LastEvent>,
}

impl SessionRow {
    #[must_use]
    pub fn new(meta: SessionMeta) -> Self {
        Self {
            meta,
            root: None,
            branch: None,
            worked: Vec::new(),
            running: None,
            archived: false,
            kept: false,
            pinned: false,
            ended: None,
        }
    }

    with_fields!(
        with_root => root: Option<PathBuf>,
        with_branch => branch: Option<String>,
        with_worked => worked: Vec<String>,
        with_running => running: Option<Now>,
        with_archived => archived: bool,
        with_kept => kept: bool,
        with_pinned => pinned: bool,
        with_ended => ended: Option<LastEvent>,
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
    /// Whether any of them has it in view.
    pub attended: bool,
    /// The last thing its owner should hear of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<LastEvent>,
    /// Whether a command of it waits for an app with a browser to open it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wants_browser: bool,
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
            attended: false,
            event: None,
            wants_browser: false,
        }
    }

    with_fields!(
        with_line => line: Option<String>,
        with_agents => agents: u32,
        with_surfaces => surfaces: u32,
        with_attended => attended: bool,
        with_event => event: Option<LastEvent>,
        with_wants_browser => wants_browser: bool,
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
    /// As [`SessionRow::root`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<PathBuf>,
    /// Whether it is a chat, which belongs to no project.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat: bool,
    /// As [`SessionRow::worked`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worked: Vec<String>,
    pub running: Now,
    /// As [`SessionRow::ended`], for one that rests and that no surface shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<LastEvent>,
}

impl RunningRow {
    #[must_use]
    pub fn new(id: SessionId, cwd: PathBuf, title: Option<String>, running: Now) -> Self {
        Self {
            id,
            cwd,
            title,
            root: None,
            chat: false,
            worked: Vec::new(),
            running,
            ended: None,
        }
    }

    with_fields!(
        with_root => root: Option<PathBuf>,
        with_chat => chat: bool,
        with_worked => worked: Vec<String>,
        with_ended => ended: Option<LastEvent>,
    );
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
    /// What it means when this app is gone without a word, if not what
    /// `session.on_disconnect` says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_lost: Option<OnLost>,
    /// Whether this app goes on showing the session when its host has ended, and opens it
    /// again when it is needed. Its host then ends as
    /// [`Present`](super::connection::Present::reopens) says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reopens: bool,
    /// The replies to what the last answer said it [needs](Need).
    #[serde(default)]
    pub answers: Answers,
    /// MCP servers of the app, for a host that starts for this. To replace those of one that
    /// runs, and to hear what came of them, the app gives them again with
    /// [`GiveServers`](super::connection::GiveServers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Vec<GivenServer>>,
    /// Whether this app has a browser for the model, for a host that starts for this. The app
    /// offers it to each host too, with [`OfferBrowser`](super::connection::OfferBrowser).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub browser: bool,
    /// Whether this app can show canvases, for a host that starts for this. The app offers that
    /// to each host too, with [`OfferCanvases`](super::connection::OfferCanvases).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub canvases: bool,
    /// The agent that the session is, for a program that builds its own. The program gives it
    /// each time it opens the session, since only its instructions are stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<DescribedAgent>,
}

impl OpenSession {
    #[must_use]
    pub fn new(which: Which) -> Self {
        Self {
            which,
            shown: Shown::default(),
            on_lost: None,
            reopens: false,
            answers: Answers::default(),
            mcp_servers: None,
            browser: false,
            canvases: false,
            agent: None,
        }
    }

    with_fields!(
        with_shown => shown: Shown,
        with_on_lost => on_lost: Option<OnLost>,
        with_reopens => reopens: bool,
        with_answers => answers: Answers,
        with_mcp_servers => mcp_servers: Option<Vec<GivenServer>>,
        with_browser => browser: bool,
        with_canvases => canvases: bool,
        with_agent => agent: Option<DescribedAgent>,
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
    New(StartSession),
}

/// A session that is to be made.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StartSession {
    /// The folder it works in. A chat has one of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// Whether it is a chat, which belongs to no project and takes no `cwd` and no worktree.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PermissionMode>,
    #[serde(default)]
    pub worktree: WorktreeChoice,
    /// The branch or commit that a new worktree starts from, which is where the folder's
    /// checkout is when nothing is said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// What a plugin asked for it for, as `ui.switch` said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// Whether it only reads, where the sandbox can hold it to that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// The one command that its model can run, as `ui.switch` said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_command: Option<String>,
    /// The session whose `session.handoff` wrote its first message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed_off_from: Option<SessionId>,
}

impl StartSession {
    #[must_use]
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            cwd: Some(cwd),
            ..Self::default()
        }
    }

    /// A chat, in a folder of its own.
    #[must_use]
    pub fn chat() -> Self {
        Self {
            chat: true,
            ..Self::default()
        }
    }

    with_fields!(
        with_model => model: Option<String>,
        with_effort => effort: Option<ReasoningEffort>,
        with_mode => mode: Option<PermissionMode>,
        with_worktree => worktree: WorktreeChoice,
        with_base => base: Option<String>,
        with_purpose => purpose: Option<String>,
        with_read_only => read_only: bool,
        with_only_command => only_command: Option<String>,
        with_handed_off_from => handed_off_from: Option<SessionId>,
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

/// Say how much it counts from here on that this app has a session open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PresentSession {
    pub handle: String,
    /// A change to [`Shown::Preview`] is leaving, as closing the session is.
    #[serde(rename = "as")]
    pub shown: Shown,
    /// Whether the owner has the session in view, for a [`Shown::Surface`].
    pub in_view: bool,
}

impl PresentSession {
    #[must_use]
    pub fn new(handle: impl Into<String>, shown: Shown, in_view: bool) -> Self {
        Self {
            handle: handle.into(),
            shown,
            in_view,
        }
    }
}

/// Say whether this app tells the owner what the sessions want of them while they look elsewhere.
/// While any app does, no session shows a notification of the system.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TellOwner {
    pub on: bool,
}

impl TellOwner {
    #[must_use]
    pub fn new(on: bool) -> Self {
        Self { on }
    }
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
    /// The files that trust covers, from the root, and the `.mcp.json` of the folder, whose
    /// servers wait for trust and then for an approval each.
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

/// Settle whether the project of a folder is trusted, before any session is opened there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TrustFolder {
    pub path: PathBuf,
    /// What the owner said to the [`FolderTrust::needs`] of the call before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<TrustAnswer>,
}

impl TrustFolder {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path, answer: None }
    }

    with_fields!(with_answer => answer: Option<TrustAnswer>);
}

/// What came of [`TrustFolder`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FolderTrust {
    /// What the owner has to be asked. Without it a session can be opened there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<TrustNeed>,
}

impl FolderTrust {
    #[must_use]
    pub fn new(needs: Option<TrustNeed>) -> Self {
        Self { needs }
    }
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
    /// End the session too when nobody else has it open, and otherwise only interrupt its
    /// turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub end: bool,
    /// Delete the session once it has ended, with the folder it had for itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delete: bool,
}

impl CloseSession {
    #[must_use]
    pub fn new(handle: impl Into<String>) -> Self {
        Self {
            handle: handle.into(),
            end: false,
            delete: false,
        }
    }

    #[must_use]
    pub fn with_delete(mut self, delete: bool) -> Self {
        self.delete = delete;
        self
    }

    #[must_use]
    pub fn with_end(mut self, end: bool) -> Self {
        self.end = end;
        self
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

/// Read the conversation of a session from its log, as the events that it is made of. Nothing is
/// started or run for it. For a surface that draws events: an app has [`ReadSession`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadEvents {
    pub id: SessionId,
    /// The events around the one with this `seq`. Left out, the newest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub around: Option<u64>,
}

impl ReadEvents {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self { id, around: None }
    }

    with_fields!(with_around => around: Option<u64>);
}

/// Read a file that was sent with a message of a session, without opening it, a part of at most
/// 2 MiB at a time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadSessionBlob {
    pub id: SessionId,
    #[serde(flatten)]
    pub part: ReadBlob,
}

impl ReadSessionBlob {
    #[must_use]
    pub fn new(id: SessionId, part: ReadBlob) -> Self {
        Self { id, part }
    }
}

/// Read what commands of a session changed, without opening it, as
/// [`ReadCommandChanges`](crate::connection::ReadCommandChanges) does in one that is open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadSessionChanges {
    pub id: SessionId,
    /// The ids of their calls.
    pub calls: Vec<String>,
}

impl ReadSessionChanges {
    #[must_use]
    pub fn new(id: SessionId, calls: Vec<String>) -> Self {
        Self { id, calls }
    }
}

/// Read how one file differs, as it was when [`ReadSessionChanges`] was answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadSessionFile {
    pub id: SessionId,
    /// One of the files of the command.
    pub file: ChangedFile,
    /// How many unchanged lines to have before and after each change, 3 when absent. A
    /// number larger than any file gives all of its lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub around: Option<u32>,
}

impl ReadSessionFile {
    #[must_use]
    pub fn new(id: SessionId, file: ChangedFile) -> Self {
        Self {
            id,
            file,
            around: None,
        }
    }

    with_fields!(with_around => around: Option<u32>);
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

/// Make a chat a project: a new folder with a copy of its files, where the session goes on.
///
/// A failure leaves the chat as it was. The owner is asked about trust at the next start only
/// when the chat has files that trust is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MakeProject {
    pub id: SessionId,
    /// The folder to make, which is not there yet.
    pub path: PathBuf,
    /// What the owner calls the project, when that is not the name of the folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether to make it a git repository, which has no commit yet.
    #[serde(default)]
    pub git: bool,
}

impl MakeProject {
    #[must_use]
    pub fn new(id: SessionId, path: PathBuf, git: bool) -> Self {
        Self {
            id,
            path,
            name: None,
            git,
        }
    }

    with_fields!(with_name => name: Option<String>);
}

/// An open session goes on in another folder: a new one that got a worktree for its first
/// message, as another session, or a chat that was made a project or one that was moved to a
/// worktree, under the same `id`. The handle is now that one's, and the app joins it anew.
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

/// Which providers the config names. No key is read, and no provider is asked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListProviders {
    /// The folder whose project has a say too. Without it only the owner's own config counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl ListProviders {
    with_fields!(
        with_cwd => cwd: Option<PathBuf>,
    );
}

/// The configured providers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProviderList {
    pub providers: Vec<ConfiguredProvider>,
    /// Whether no session can start before a provider is set up, because no model is
    /// configured that a new one would ask.
    pub needs_setup: bool,
}

impl ProviderList {
    #[must_use]
    pub fn new(providers: Vec<ConfiguredProvider>, needs_setup: bool) -> Self {
        Self {
            providers,
            needs_setup,
        }
    }
}

/// What can be set up: the built-in providers first, then those of the public catalog. It
/// looks for the servers that run on this machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListChoices {}

/// Ask a provider for its models, which is also how its key is checked. It is free, and
/// writes nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CheckProvider {
    #[serde(flatten)]
    pub setup: ProviderSetup,
}

impl CheckProvider {
    #[must_use]
    pub fn new(setup: ProviderSetup) -> Self {
        Self { setup }
    }
}

/// Write a provider to the owner's config in one step, and its key to the keychain. It is
/// not checked again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AddProvider {
    #[serde(flatten)]
    pub setup: ProviderSetup,
}

impl AddProvider {
    #[must_use]
    pub fn new(setup: ProviderSetup) -> Self {
        Self { setup }
    }
}

/// Give a configured provider another key, once the provider has taken it. Nothing is written
/// when it refuses the key or does not answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SetProviderKey {
    /// What the config calls the provider.
    pub name: String,
    pub key: SetupKey,
}

impl SetProviderKey {
    #[must_use]
    pub fn new(name: impl Into<String>, key: SetupKey) -> Self {
        Self {
            name: name.into(),
            key,
        }
    }
}

/// List the models that could review commands in the permission mode `auto`. It writes
/// nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListReviewers {
    /// The first provider, which is not added yet, with the model that new sessions will
    /// start on. The answer then has no choices when there is nothing to choose: the config
    /// says already how commands are allowed, or nothing can review them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<ProviderSetup>,
}

impl ListReviewers {
    #[must_use]
    pub fn new(setup: Option<ProviderSetup>) -> Self {
        Self { setup }
    }
}

/// Take a provider out of the owner's config, and its stored key with it. One that a model in
/// the config needs is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RemoveProvider {
    pub name: String,
}

impl RemoveProvider {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// Ask a configured provider for its models, for free.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TestProvider {
    pub name: String,
}

impl TestProvider {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// A provider that answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProviderTested {
    /// What it answered, and what is known of the models that the config names, in Markdown.
    pub markdown: String,
}

impl ProviderTested {
    #[must_use]
    pub fn new(markdown: impl Into<String>) -> Self {
        Self {
            markdown: markdown.into(),
        }
    }
}

/// The models that a new session could ask. For a session that is open, its own
/// `session.models` also says what a change would cost.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListModels {
    /// The folder whose project has a say too. Without it only the owner's own config counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// Whether to ask every provider again. Otherwise a list that is kept is enough.
    #[serde(default)]
    pub refresh: bool,
}

impl ListModels {
    with_fields!(
        with_cwd => cwd: Option<PathBuf>,
        with_refresh => refresh: bool,
    );
}

/// Have new sessions start on a model, in the owner's config.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SetDefaultModel {
    /// As `provider/model`.
    pub model: String,
    /// The effort it is asked for. Without one that is left to the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl SetDefaultModel {
    #[must_use]
    pub fn new(model: impl Into<String>, effort: Option<String>) -> Self {
        Self {
            model: model.into(),
            effort,
        }
    }
}

/// The default model was written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DefaultModelSet {
    /// The config file that names it.
    pub path: String,
}

impl DefaultModelSet {
    #[must_use]
    pub fn new(path: impl Into<String>) -> Self {
        Self { path: path.into() }
    }
}
