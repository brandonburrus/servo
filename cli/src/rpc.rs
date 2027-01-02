//! `servo rpc`: one process that an app starts and talks to, for every session it shows.
//!
//! The protocol is `spec/tech/rpc.md`. This process holds no session: each runs in its host,
//! and what the app says to one is passed on unread (`passing.rs`). What this process answers
//! itself is which sessions there are (`listing.rs`), what a stored one says (`reading.rs`),
//! how one is opened (`opening.rs`), what else is done with one that is stored (`keeping.rs`),
//! how a chat becomes a project (`projecting.rs`), which providers and models there are
//! (`providing.rs`), and which projects there are (`workspaces.rs`) with their files
//! (`files.rs`). The settings, and what Servo says about itself, are in `settings.rs`,
//! and the definitions of agents in `agents.rs`.
//! Agent Plugins are in `packing.rs`, and MCP servers in `mcp.rs`.
//! The records behind a session are in `inspecting.rs`, and voice input is in `voicing.rs`.
//! What holds the browser of an app to its sites is in `browsing.rs`.

mod agents;
mod attention;
mod automations;
mod branching;
mod browsing;
mod card;
mod files;
mod inspecting;
mod keeping;
mod listing;
mod mcp;
mod memories;
mod opening;
mod packing;
mod passing;
mod projecting;
mod providing;
mod pulling;
mod reading;
mod reflection;
mod scripting;
mod settings;
mod signing;
mod skills;
#[cfg(not(feature = "voice"))]
#[path = "rpc/voiceless.rs"]
mod voicing;
#[cfg(feature = "voice")]
mod voicing;
mod widgets;
mod workflows;
mod workspaces;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use servo_agent_core::connection::{
    Incoming, Lane, Outbound, Reader, encode_refusal, encode_reply, encode_tell, pass_reply,
};
use servo_agent_core::host::{BrowserLender, Teller};
use servo_agent_core::{ConfigOverride, ProjectConfigPolicy};
use servo_agent_plugin_sdk::framing::read_params;
use servo_agent_plugin_sdk::protocol::connection::{
    Call, INVALID_PARAMS, INVALID_REQUEST, NOT_GREETED, PARSE_ERROR, Tell, UNKNOWN_METHOD,
};
use servo_agent_plugin_sdk::protocol::rpc::{
    AddPrompt, AddProvider, AdmitBrowser, ApprovePackage, ArchiveSession, AttachFile, Bye,
    CancelGitHubSignIn, CancelMcpSignIn, CancelVoice, ChangeMemory, ChangePackage, ChangePull,
    CheckMcpServer, CheckProvider, ClearBrowser, CloseRecords, CloseSession, CreateAutomation,
    CreateWorkspace, DecideSuggestion, DeleteAgent, DeleteSession, DeleteSkill, ExportSession,
    FindFiles, FindNamed, FindPackage, FindPackageUpdate, FindRecords, FindReferences,
    ForgetBrowserSite, ForkSession, Hello, IN_SESSION, InSession, InstallVoice, KeepBrowserTabs,
    KeepSession, LendBrowser, ListAgents, ListAutomations, ListBranches, ListChoices, ListFiles,
    ListFolders, ListMcpServers, ListMemories, ListModels, ListOpenPulls, ListPackages,
    ListPrompts, ListProviders, ListPullChoices, ListPulls, ListReviewers, ListScripts,
    ListSessions, ListSettings, ListSkills, ListThemes, ListWidgets, ListWorkflows, ListWorkspaces,
    LookAtAutomation, LookAtWidget, MakeProject, MoveToWorktree, OpenFolder, OpenRecords,
    OpenSession, PROTOCOL, PinSession, PresentSession, PullSuggestions, ReadAgent, ReadAppSettings,
    ReadAttention, ReadAutomation, ReadAutomationNews, ReadAutomationOf, ReadBrowserProjects,
    ReadBrowserTabs, ReadCard, ReadChangelog, ReadCheckLog, ReadDeletion, ReadEvents, ReadFace,
    ReadFile, ReadForkChanges, ReadForkFile, ReadGitHub, ReadPull, ReadRecords, ReadReflection,
    ReadSession, ReadSessionBlob, ReadSessionChanges, ReadSessionFile, ReadSkill, ReadStorage,
    ReadSuggestion, ReadUncommitted, ReadUncommittedFile, ReadUsage, ReadVoice, ReadWorkflow,
    RemoveAutomation, RemoveMcpServer, RemovePackage, RemoveProvider, RemoveVoice, RemoveWidget,
    RenameSession, RerunCheck, ReviewSuggestion, RunAutomation, RunDoctor, SaveMcpServer,
    SearchSessions, SeeSession, SetDefaultModel, SetProviderKey, SetScript, SetSetting, SetWidget,
    SetWorkspace, SignInToGitHub, SignInToMcp, SignOutOfGitHub, SignOutOfMcp, StartFromPull,
    StartVoice, StopSession, StopVoice, SwitchBranch, TakeDownload, TakeFork, TellOwner,
    TestAutomation, TestProvider, TrustFolder, TryAddress, TurnOffAutomation, TurnOnAutomation,
    TurnOnWidget, UnsetSetting, UntakeFork, WatchFiles, WatchSessions, Welcome, WriteAgent,
    WriteFile, WriteSkill,
};
use servo_agent_plugin_sdk::{EmptyResult, Error, ErrorCode, RpcError, TrimRequest};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::sync::CancellationToken;

use crate::app::Given;
use crate::args::Fail;
use crate::host::{self, Hosts, Library};
use crate::projects::Projects;
use crate::sessions::{self, stopping};
use crate::version::VERSION as SERVO_VERSION;
use branching::Comparing;
use browsing::Browsing;
use files::Watching;
use inspecting::Inspecting;
use keeping::Searching;
use listing::Listing;
use mcp::SigningIn;
use packing::Packing;
use passing::{Joint, Link};
use pulling::Pulling;
use reading::Reading;
use signing::Signing;
use workspaces::Places;

/// Have the task of each call answer it, by the name that the protocol gives the call.
macro_rules! dispatch {
    ($app:ident, $id:ident, $method:ident, $params:ident, { $($call:ident => $work:expr,)+ }) => {
        match $method {
            $(<$call as Call>::METHOD => $app.run::<$call, _>($id, $params, $work),)+
            _ => {
                let problem = format!("servo rpc has no method {}", $method);
                $app.refuse($id, &RpcError::with_code(UNKNOWN_METHOD, problem));
            }
        }
    };
}

/// The most that one message from an app may hold, as for a host.
const MESSAGE_MOST: usize = 64 * 1024 * 1024;

/// How much may wait for the app before no more is read from the hosts.
const UNREAD_MOST: usize = 8 * 1024 * 1024;

/// How many sessions an app can have open.
const SESSIONS_MOST: usize = 64;

/// How long the hosts have to answer that an app leaves, and an app to read what is left.
const LETS_GO: Duration = Duration::from_secs(5);

/// How long a host has to end its session, with every job and agent of it.
const ENDS: Duration = Duration::from_secs(30);

/// Serve the app at standard input and output until it goes.
pub(crate) fn run(overrides: Vec<ConfigOverride>, plugins: Vec<PathBuf>) -> Result<u8, Fail> {
    let app = app(overrides, plugins, At::Process)?;
    let runtime = crate::driving_runtime()?;
    let served = runtime.block_on(app.serve(tokio::io::stdin(), tokio::io::stdout()));
    // An app that is gone can have left its end of the input open, and a read of it never ends.
    runtime.abandon();
    served.map(|()| 0)
}

/// Serve the editor at standard input and output until it goes. The plugin that speaks its
/// protocol is an app of this same process.
pub(crate) fn run_acp(overrides: Vec<ConfigOverride>) -> Result<u8, Fail> {
    let app = app(overrides, Vec::new(), At::Process)?;
    let runtime = crate::driving_runtime()?;
    let served = runtime.block_on(async {
        let (near, far) = tokio::io::duplex(PIPE);
        let (from_app, to_app) = tokio::io::split(far);
        let editor = (tokio::io::stdin(), tokio::io::stdout());
        let agent = servo_agent_plugin_acp::serve(SERVO_VERSION, editor, tokio::io::split(near));
        let (served, translated) = tokio::join!(app.serve(from_app, to_app), agent);
        translated.map_err(|error| {
            Fail::new(
                error.to_string(),
                "servo acp is for editors, which write one JSON-RPC message on each line",
            )
        })?;
        served
    });
    // As for an app.
    runtime.abandon();
    served.map(|()| 0)
}

/// How much is on its way between the two sides of `servo acp`, and of a page.
const PIPE: usize = 64 * 1024;

/// One end of a pipe with a `servo rpc` at the other, for a page in a browser. The app goes on
/// in `apps` until the end that is given out is dropped.
#[cfg(feature = "web")]
pub(crate) fn piped(
    overrides: Vec<ConfigOverride>,
    plugins: Vec<PathBuf>,
    apps: &tokio_util::task::TaskTracker,
) -> tokio::io::DuplexStream {
    let (near, far) = tokio::io::duplex(PIPE);
    match app(overrides, plugins, At::Page) {
        Ok(app) => {
            apps.spawn(async move {
                let (from_app, to_app) = tokio::io::split(far);
                if let Err(fail) = app.serve(from_app, to_app).await {
                    crate::style::say(fail);
                }
            });
        }
        // With the other end gone, so is the connection of the page.
        Err(fail) => crate::style::say(fail),
    }
    near
}

fn app(overrides: Vec<ConfigOverride>, plugins: Vec<PathBuf>, at: At) -> Result<Arc<App>, Fail> {
    let home = sessions::home()?;
    let hosts = host::hosts()?;
    let mut app = App::new(home, hosts, Given::from(overrides), at);
    app.plugins = plugins;
    Ok(Arc::new(app))
}

/// Where an app is, seen from this process.
#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    /// It started this process, so what it says of its place can be believed.
    Process,
    /// It is a page in a browser, which can be anywhere.
    Page,
}

/// The app at the other end, and what it has open.
///
/// `servo web` has one for each page, so nothing here may count on the end of the process:
/// what goes on by itself ends with `over`.
struct App {
    home: PathBuf,
    at: At,
    /// Cancelled once the app is gone.
    over: CancellationToken,
    /// What is on its way to the app.
    out: Outbound,
    /// For sessions that somebody is at, and for those that are only looked at.
    hosts: Arc<Hosts>,
    previews: Hosts,
    library: Library,
    projects: Projects,
    /// The folders of the plugins that the sessions it starts have.
    plugins: Vec<PathBuf>,
    listing: Listing,
    places: Arc<Places>,
    pulling: Pulling,
    signing: Signing,
    signing_in: SigningIn,
    packing: Packing,
    watching: Watching,
    comparing: Comparing,
    reading: Reading,
    inspecting: Inspecting,
    searching: Searching,
    /// Kept while the app tells the owner what the sessions want.
    teller: Mutex<Option<Teller>>,
    lender: Mutex<Option<BrowserLender>>,
    browsing: Browsing,
    widgets: servo_agent_plugin_widgets::Library,
    #[cfg(feature = "voice")]
    voicing: voicing::Voicing,
    greeting: Mutex<Greeting>,
    open: Mutex<Open>,
    asked: Mutex<Asked>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Greeting {
    Awaited,
    Given,
    /// The app speaks another protocol.
    Mismatched,
}

/// The sessions that the app has open, by handle.
#[derive(Default)]
struct Open {
    links: BTreeMap<String, Arc<Link>>,
    /// How many are being opened.
    opening: usize,
    /// How many handles were given out.
    given: u64,
    /// How the app went, after which it opens nothing more.
    gone: Option<Gone>,
}

/// How an app goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gone {
    /// It said so, and leaves its sessions.
    OnPurpose,
    /// Without a word, so each host takes it for a lost terminal.
    Lost,
}

/// What hosts asked of the app and it has not answered, by the number the app knows it by.
#[derive(Default)]
struct Asked {
    waiting: BTreeMap<u64, (Arc<Joint>, u64)>,
    last: u64,
}

impl App {
    fn new(home: PathBuf, hosts: Hosts, given: Given, at: At) -> Self {
        let projects = Projects::new(ProjectConfigPolicy::RequireTrust, given);
        let previews = hosts.for_preview();
        let hosts = Arc::new(hosts);
        let index = Arc::default();
        Self {
            library: Library::new(Arc::clone(&hosts), projects.clone()),
            listing: Listing::new(home.clone(), Arc::clone(&index)),
            places: Arc::new(Places::new(home.clone(), index, projects.clone())),
            plugins: Vec::new(),
            pulling: Pulling::default(),
            signing: Signing::default(),
            signing_in: SigningIn::default(),
            packing: Packing::default(),
            watching: Watching::default(),
            comparing: Comparing::default(),
            reading: Reading::new(&home),
            inspecting: Inspecting::default(),
            searching: Searching::default(),
            teller: Mutex::default(),
            lender: Mutex::default(),
            browsing: Browsing::default(),
            widgets: servo_agent_plugin_widgets::Library::new(Arc::new(
                crate::widgets::Host::default(),
            )),
            #[cfg(feature = "voice")]
            voicing: voicing::Voicing::new(std::env::current_exe().ok()),
            home,
            at,
            over: CancellationToken::new(),
            out: Outbound::new(),
            hosts,
            previews,
            projects,
            greeting: Mutex::new(Greeting::Awaited),
            open: Mutex::default(),
            asked: Mutex::default(),
        }
    }

    /// Answer the app and pass on what it says, until its input ends.
    async fn serve(
        self: &Arc<Self>,
        input: impl AsyncRead + Unpin,
        output: impl AsyncWrite + Unpin,
    ) -> Result<(), Fail> {
        if crate::update::is_of_the_app() {
            // An update of the package puts another program in its place, while this one goes on.
            let hosts = Arc::clone(&self.hosts);
            tokio::spawn(async move { hosts.keep_program().await });
        }
        let mut writing = std::pin::pin!(self.out.write_to(output));
        let read = tokio::select! {
            read = self.read(Reader::new(input, MESSAGE_MOST)) => Some(read),
            // It takes nothing any more, so it is gone.
            _ = &mut writing => None,
        };
        let gone = match &read {
            Some(Ok(true)) => Gone::OnPurpose,
            // A closed tab and a phone that locks look the same, and neither is a lost terminal.
            _ if self.at == At::Page => Gone::OnPurpose,
            _ => Gone::Lost,
        };
        self.end(gone).await;
        if read.is_some() {
            let _ = tokio::time::timeout(LETS_GO, writing).await;
        }
        read.map_or(Ok(()), |read| read.map(drop))
    }

    /// Let go of every session, and end what goes on by itself. Only the answers that are on
    /// their way are still written.
    async fn end(&self, gone: Gone) {
        let links = {
            let mut open = self.open();
            open.gone = Some(gone);
            std::mem::take(&mut open.links)
        };
        futures::future::join_all(links.values().map(|link| link.end(gone))).await;
        self.signing.end();
        self.signing_in.end_all();
        self.searching.end();
        #[cfg(feature = "voice")]
        self.voicing.end_all();
        self.teller
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.lender
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.over.cancel();
        self.out.close();
    }

    /// Do `work` in a task of its own for as long as the app is there.
    fn go_on_with(
        &self,
        work: impl Future<Output = ()> + Send + 'static,
    ) -> tokio::task::JoinHandle<()> {
        let over = self.over.clone();
        tokio::spawn(async move {
            over.run_until_cancelled(work).await;
        })
    }

    /// Take what the app says until its input ends, and say whether it goes on purpose.
    async fn read(
        self: &Arc<Self>,
        mut input: Reader<impl AsyncRead + Unpin>,
    ) -> Result<bool, Fail> {
        let mut bye = false;
        loop {
            match input.next().await {
                Ok(Some(Incoming::Call { id, method, params })) => {
                    self.called(id, &method, &params);
                }
                Ok(Some(Incoming::Tell { method, .. })) => bye |= method == Bye::METHOD,
                Ok(Some(Incoming::Reply { id, result })) => self.answered(id, &result),
                Ok(Some(Incoming::Malformed { id, message })) => {
                    if let Some(id) = id {
                        self.refuse(id, &RpcError::with_code(INVALID_REQUEST, message));
                    }
                }
                Ok(None) => return Ok(bye),
                Err(error) => {
                    let refusal = RpcError::with_code(PARSE_ERROR, error.to_string());
                    self.out.push(Lane::Quick, encode_refusal(None, &refusal));
                    return Err(Fail::new(
                        format!("the app could not be understood: {error}"),
                        "servo rpc is for apps, which write one JSON-RPC message on each line",
                    ));
                }
            }
        }
    }

    /// Do what the app asks for.
    ///
    /// What has to be in order with the messages after it is done before this returns.
    fn called(self: &Arc<Self>, id: u64, method: &str, params: &RawValue) {
        let greeting = *self.greeting.lock().unwrap_or_else(PoisonError::into_inner);
        if (method == Hello::METHOD) != (greeting == Greeting::Awaited)
            || greeting == Greeting::Mismatched
        {
            let problem = match greeting {
                Greeting::Awaited => "say hello first".to_owned(),
                Greeting::Given => "hello was said already".to_owned(),
                Greeting::Mismatched => format!("this servo speaks protocol {PROTOCOL}"),
            };
            return self.refuse(id, &RpcError::with_code(NOT_GREETED, problem));
        }
        if let Some(name) = method.strip_prefix(IN_SESSION) {
            let passed = read::<InSession<Box<RawValue>>>(params)
                .and_then(|asked| self.link(&asked.handle)?.call(id, name, &asked.params));
            if let Err(error) = passed {
                self.refuse(id, &error);
            }
            return;
        }
        match method {
            Hello::METHOD => self.answer(id, self.greet(params)),
            OpenSession::METHOD => match read_call(params) {
                Ok(asked) => drop(tokio::spawn(Arc::clone(self).open_session(id, asked))),
                Err(error) => self.refuse(id, &error),
            },
            CloseSession::METHOD => {
                let closed = read_call::<CloseSession>(params)
                    .and_then(|asked| Ok((self.close(&asked.handle)?, asked)));
                let app = Arc::clone(self);
                match closed {
                    Ok((link, asked)) => self.begin(id, async move {
                        link.leave(asked.end).await;
                        if asked.delete {
                            app.delete_ended(&link.session()).await?;
                        }
                        Ok(EmptyResult::new())
                    }),
                    Err(error) => self.refuse(id, &error),
                }
            }
            _ => dispatch!(self, id, method, params, {
                ListSessions => |app, asked: ListSessions| async move {
                    app.listing.page(asked).await.map_err(refusal)
                },
                WatchSessions => |app, _: WatchSessions| async move {
                    let watched = app.listing.watch(&app.out).await;
                    let (now, tells) = watched.map_err(refusal)?;
                    if let Some(tells) = tells {
                        app.go_on_with(tells);
                    }
                    Ok(now)
                },
                ReadSession => |app, asked: ReadSession| async move {
                    app.reading.page(asked).await.map_err(refusal)
                },
                ReadEvents => keeping::events,
                ReadSessionBlob => |app, asked: ReadSessionBlob| async move {
                    app.reading.blob(asked).await.map_err(refusal)
                },
                ReadSessionChanges => |app, asked: ReadSessionChanges| async move {
                    reading::changes(app, asked).await.map_err(refusal)
                },
                ReadSessionFile => |app, asked: ReadSessionFile| async move {
                    reading::file_changes(app, asked).await.map_err(refusal)
                },
                PresentSession => opening::present,
                TellOwner => keeping::tell,
                StopSession => |_, asked: StopSession| async move {
                    let stopped = stopping::stop(&asked.id).await;
                    stopped.map_err(|fail| failure(&fail))?;
                    Ok(EmptyResult::new())
                },
                SearchSessions => keeping::search,
                RenameSession => keeping::rename,
                SeeSession => keeping::seen,
                KeepSession => keeping::keep,
                ArchiveSession => keeping::archive,
                PinSession => keeping::pin,
                StartFromPull => keeping::started_from,
                ReadCard => card::read,
                ReadDeletion => keeping::deletion,
                DeleteSession => keeping::delete,
                MakeProject => projecting::make,
                MoveToWorktree => branching::relocate,
                ExportSession => keeping::export,
                ForkSession => keeping::fork,
                ReadForkChanges => keeping::fork_changes,
                ReadForkFile => keeping::fork_file,
                TakeFork => keeping::take,
                UntakeFork => keeping::untake,
                ListProviders => providing::list,
                ListChoices => providing::choices,
                CheckProvider => providing::check,
                AddProvider => providing::add,
                SetProviderKey => providing::set_key,
                ListReviewers => providing::reviewers,
                RemoveProvider => providing::remove,
                TestProvider => providing::test,
                ListModels => providing::models,
                SetDefaultModel => providing::set_default,
                ListWorkspaces => workspaces::list,
                SetWorkspace => workspaces::set,
                CreateWorkspace => workspaces::create,
                FindReferences => pulling::references,
                ListPulls => pulling::list,
                ListOpenPulls => pulling::list_open,
                ReadPull => pulling::read,
                ListPullChoices => pulling::choices,
                ChangePull => pulling::change,
                ReadCheckLog => pulling::log,
                ReadFace => pulling::face,
                RerunCheck => pulling::rerun,
                ReadGitHub => signing::status,
                SignInToGitHub => signing::sign_in,
                CancelGitHubSignIn => signing::cancel,
                SignOutOfGitHub => signing::sign_out,
                ListBranches => branching::list,
                SwitchBranch => branching::switch,
                FindNamed => branching::named,
                ReadUncommitted => branching::changes,
                ReadUncommittedFile => branching::file_changes,
                ListFolders => workspaces::folders,
                OpenFolder => workspaces::open,
                TrustFolder => opening::trust,
                ListFiles => files::list,
                FindFiles => files::find,
                ReadFile => files::read,
                WriteFile => files::write,
                AttachFile => files::attach,
                WatchFiles => files::watch,
                ListScripts => scripting::list,
                SetScript => scripting::set,
                TryAddress => scripting::try_address,
                ReadAppSettings => settings::app,
                ListSettings => settings::list,
                SetSetting => settings::set,
                UnsetSetting => settings::unset,
                ListPrompts => settings::prompts,
                AddPrompt => settings::add_prompt,
                ReadUsage => settings::used,
                ReadStorage => settings::stored,
                TrimRequest => settings::trim,
                RunDoctor => settings::examine,
                ReadChangelog => settings::changelog,
                OpenRecords => inspecting::open,
                ReadRecords => inspecting::read,
                FindRecords => inspecting::find,
                CloseRecords => inspecting::close,
                ReadVoice => voicing::status,
                InstallVoice => voicing::install,
                RemoveVoice => voicing::remove,
                StartVoice => voicing::start,
                StopVoice => voicing::stop,
                CancelVoice => voicing::cancel,
                AdmitBrowser => browsing::admit,
                ReadBrowserTabs => browsing::tabs::read,
                KeepBrowserTabs => browsing::tabs::keep,
                TakeDownload => browsing::downloads::take,
                LendBrowser => browsing::lend,
                ReadBrowserProjects => browsing::profiles::read,
                ForgetBrowserSite => browsing::profiles::forget,
                ClearBrowser => browsing::profiles::clear,
                ListAgents => agents::list,
                ReadAgent => agents::read,
                WriteAgent => agents::write,
                DeleteAgent => agents::delete,
                ListSkills => skills::list,
                ReadSkill => skills::read,
                WriteSkill => skills::write,
                DeleteSkill => skills::delete,
                ListThemes => settings::themes,
                ListPackages => packing::list,
                FindPackage => packing::find,
                FindPackageUpdate => packing::find_update,
                ApprovePackage => packing::approve,
                ChangePackage => packing::set,
                RemovePackage => packing::remove,
                ListMcpServers => mcp::list,
                CheckMcpServer => mcp::check,
                SaveMcpServer => mcp::save,
                RemoveMcpServer => mcp::remove,
                SignInToMcp => mcp::sign_in,
                CancelMcpSignIn => mcp::cancel,
                SignOutOfMcp => mcp::sign_out,
                ReadAttention => attention::read,
                ListMemories => memories::list,
                ChangeMemory => memories::change,
                ReadReflection => reflection::read,
                ReadSuggestion => reflection::suggestion,
                DecideSuggestion => reflection::decide,
                PullSuggestions => reflection::pull,
                ReviewSuggestion => reflection::review,
                ReadAutomationNews => automations::news,
                ListAutomations => automations::list,
                ReadAutomation => automations::read,
                ReadAutomationOf => automations::of,
                LookAtAutomation => automations::look,
                TurnOnAutomation => automations::turn_on,
                TurnOffAutomation => automations::turn_off,
                RunAutomation => automations::run,
                TestAutomation => automations::test,
                RemoveAutomation => automations::remove,
                CreateAutomation => automations::create,
                ListWorkflows => workflows::list,
                ReadWorkflow => workflows::read,
                ListWidgets => widgets::list,
                LookAtWidget => widgets::look,
                TurnOnWidget => widgets::turn_on,
                SetWidget => widgets::set,
                RemoveWidget => widgets::remove,
            }),
        }
    }

    fn greet(&self, params: &RawValue) -> Result<Welcome, RpcError> {
        let hello: Hello = read(params)?;
        let greeting = match hello.protocol == PROTOCOL {
            true => Greeting::Given,
            false => Greeting::Mismatched,
        };
        *self.greeting.lock().unwrap_or_else(PoisonError::into_inner) = greeting;
        self.hosts.draw_widgets(hello.widgets);
        #[cfg(feature = "voice")]
        self.voicing
            .greet(hello.local_voice && self.at == At::Process);
        let user = std::env::home_dir().filter(|home| home.is_absolute());
        Ok(Welcome::new(SERVO_VERSION, self.home.clone()).with_user_home(user))
    }

    /// Read what a call is given, and have `work` answer it in a task of its own.
    fn run<C: Call + Send + 'static, W>(
        self: &Arc<Self>,
        id: u64,
        params: &RawValue,
        work: impl FnOnce(Arc<Self>, C) -> W,
    ) where
        W: Future<Output = Result<C::Reply, RpcError>> + Send + 'static,
        C::Reply: Send,
    {
        match read_call(params) {
            Ok(asked) => self.begin(id, work(Arc::clone(self), asked)),
            Err(error) => self.refuse(id, &error),
        }
    }

    fn begin<T: Serialize + Send>(
        self: &Arc<Self>,
        id: u64,
        work: impl Future<Output = Result<T, RpcError>> + Send + 'static,
    ) {
        let app = Arc::clone(self);
        tokio::spawn(async move {
            let answer = work.await;
            app.answer(id, answer);
        });
    }

    fn answer(&self, id: u64, answer: Result<impl Serialize, RpcError>) {
        match answer {
            Ok(answer) => drop(self.out.push(Lane::Ordered, encode_reply(id, &answer))),
            Err(error) => self.refuse(id, &error),
        }
    }

    fn refuse(&self, id: u64, error: &RpcError) {
        self.out
            .push(Lane::Ordered, encode_refusal(Some(id), error));
    }

    fn tell<T: Tell>(&self, told: &T) {
        // Only a path that is not UTF-8 cannot be written, and those are left out before this.
        if let Ok(line) = encode_tell(told) {
            self.out.push(Lane::Ordered, line);
        }
    }

    /// Give the host that asked call `id` of the app its answer. A host that is gone has no
    /// use for it.
    fn answered(&self, id: u64, result: &Result<Box<RawValue>, RpcError>) {
        let asked = self.asked().waiting.remove(&id);
        if let Some((joint, id)) = asked {
            joint.to_host.push(Lane::Quick, pass_reply(id, result));
        }
    }

    /// The open session that `handle` names.
    fn link(&self, handle: &str) -> Result<Arc<Link>, RpcError> {
        let open = self.open();
        open.links
            .get(handle)
            .cloned()
            .ok_or_else(|| not_open(handle))
    }

    /// Take the session that `handle` names out of those that are open.
    fn close(&self, handle: &str) -> Result<Arc<Link>, RpcError> {
        let closed = self.open().links.remove(handle);
        closed.ok_or_else(|| not_open(handle))
    }

    fn open(&self) -> MutexGuard<'_, Open> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asked(&self) -> MutexGuard<'_, Asked> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn read<T: DeserializeOwned>(params: &RawValue) -> Result<T, RpcError> {
    read_params(params.get())
}

/// Read what a call is given. What is wrong is said with the value that is, unless that can be
/// a key.
fn read_call<C: Call>(params: &RawValue) -> Result<C, RpcError> {
    read(params).map_err(|error| match C::HOLDS_A_KEY {
        true => RpcError::with_code(INVALID_PARAMS, "what to set up could not be read"),
        false => error,
    })
}

fn not_open(handle: &str) -> RpcError {
    RpcError::of(
        ErrorCode::NotOpen,
        format!("no session is open as {handle}"),
        "open it with sessions.open",
    )
}

fn refusal(error: Error) -> RpcError {
    RpcError::failed(&error)
}

/// `fail` with its hint, which an [`Error`] would lose.
fn failure(fail: &Fail) -> RpcError {
    RpcError::of(ErrorCode::Other, fail.problem(), fail.hint())
}

#[cfg(test)]
pub(crate) mod tests;
