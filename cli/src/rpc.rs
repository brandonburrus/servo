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
mod branching;
mod browsing;
mod card;
mod files;
mod inspecting;
mod keeping;
mod listing;
mod mcp;
mod opening;
mod packing;
mod passing;
mod projecting;
mod providing;
mod pulling;
mod reading;
mod settings;
mod signing;
#[cfg(feature = "voice")]
mod voicing;
mod widgets;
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
use servo_agent_core::host::Teller;
use servo_agent_core::{ConfigOverride, ProjectConfigPolicy};
use servo_agent_sdk::protocol::connection::{
    Call, INVALID_PARAMS, INVALID_REQUEST, NOT_GREETED, PARSE_ERROR, Tell, UNKNOWN_METHOD,
};
use servo_agent_sdk::protocol::rpc::{
    AddPrompt, AddProvider, AdmitBrowser, ApprovePackage, ArchiveSession, AttachFile, Bye,
    CancelGitHubSignIn, CancelMcpSignIn, ChangePackage, ChangePull, CheckMcpServer, CheckProvider,
    ClearBrowser, CloseRecords, CloseSession, CreateWorkspace, DeleteAgent, DeleteSession,
    ExportSession, FindFiles, FindPackage, FindPackageUpdate, FindRecords, FindReferences,
    ForgetBrowserSite, ForkSession, Hello, IN_SESSION, InSession, KeepBrowserTabs, KeepSession,
    ListAgents, ListBranches, ListChoices, ListFiles, ListFolders, ListMcpServers, ListModels,
    ListOpenPulls, ListPackages, ListPrompts, ListProviders, ListPullChoices, ListPulls,
    ListReviewers, ListSessions, ListSettings, ListWidgets, ListWorkspaces, LookAtWidget,
    MakeProject, MoveToWorktree, OpenFolder, OpenRecords, OpenSession, PROTOCOL, PinSession,
    PresentSession, ReadAgent, ReadAppSettings, ReadBrowserProjects, ReadBrowserTabs, ReadCard,
    ReadChangelog, ReadCheckLog, ReadDeletion, ReadEvents, ReadFile, ReadForkChanges, ReadForkFile,
    ReadGitHub, ReadPull, ReadRecords, ReadSession, ReadSessionBlob, ReadStorage, ReadUsage,
    ReadVoice, RemoveMcpServer, RemovePackage, RemoveProvider, RemoveWidget, RenameSession,
    RerunCheck, RunDoctor, SaveMcpServer, SearchSessions, SeeSession, SetDefaultModel,
    SetProviderKey, SetSetting, SetWidget, SetWorkspace, SignInToGitHub, SignInToMcp,
    SignOutOfGitHub, SignOutOfMcp, StartFromPull, StopSession, SwitchBranch, TakeDownload,
    TakeFork, TellOwner, TestProvider, TrustFolder, TurnOnWidget, UnsetSetting, UntakeFork,
    WatchFiles, WatchSessions, Welcome, WriteAgent, WriteFile,
};
#[cfg(feature = "voice")]
use servo_agent_sdk::protocol::rpc::{
    CancelVoice, InstallVoice, RemoveVoice, StartVoice, StopVoice,
};
use servo_agent_sdk::{EmptyResult, Error, ErrorCode, RpcError, TrimRequest};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::app::Given;
use crate::args::Fail;
use crate::host::{self, Hosts, Library};
use crate::projects::Projects;
use crate::sessions::{self, stopping};
use crate::version::VERSION as SERVO_VERSION;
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

/// The calls that a key can be in.
const HOLD_A_KEY: [&str; 6] = [
    CheckProvider::METHOD,
    AddProvider::METHOD,
    SetProviderKey::METHOD,
    ListReviewers::METHOD,
    CheckMcpServer::METHOD,
    SaveMcpServer::METHOD,
];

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
pub(crate) fn run(overrides: Vec<ConfigOverride>) -> Result<u8, Fail> {
    let app = app(overrides)?;
    let runtime = crate::driving_runtime()?;
    let served = runtime.block_on(app.serve(tokio::io::stdin(), tokio::io::stdout()));
    // An app that is gone can have left its end of the input open, and a read of it never ends.
    runtime.abandon();
    served.map(|()| 0)
}

/// Serve the editor at standard input and output until it goes. The plugin that speaks its
/// protocol is an app of this same process.
pub(crate) fn run_acp(overrides: Vec<ConfigOverride>) -> Result<u8, Fail> {
    let app = app(overrides)?;
    let runtime = crate::driving_runtime()?;
    let served = runtime.block_on(async {
        let (near, far) = tokio::io::duplex(PIPE);
        let (from_app, to_app) = tokio::io::split(far);
        let editor = (tokio::io::stdin(), tokio::io::stdout());
        let agent = servo_agent_plugin_acp::serve(SERVO_VERSION, editor, tokio::io::split(near));
        let (served, translated) = tokio::join!(app.serve(from_app, to_app), agent);
        translated.map_err(|error| {
            Fail::new(
                format!("the editor could not be understood: {error}"),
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
    apps: &tokio_util::task::TaskTracker,
) -> tokio::io::DuplexStream {
    let (near, far) = tokio::io::duplex(PIPE);
    match app(overrides) {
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

fn app(overrides: Vec<ConfigOverride>) -> Result<Arc<App>, Fail> {
    let home = sessions::home()?;
    let hosts = host::hosts()?;
    Ok(Arc::new(App::new(home, hosts, Given::from(overrides))))
}

/// The app at the other end, and what it has open.
struct App {
    home: PathBuf,
    /// What is on its way to the app.
    out: Outbound,
    /// For sessions that somebody is at, and for those that are only looked at.
    hosts: Arc<Hosts>,
    previews: Hosts,
    library: Library,
    projects: Projects,
    listing: Listing,
    places: Arc<Places>,
    pulling: Pulling,
    signing: Signing,
    signing_in: SigningIn,
    packing: Packing,
    watching: Watching,
    reading: Reading,
    inspecting: Inspecting,
    searching: Searching,
    /// Kept while the app tells the owner what the sessions want.
    teller: Mutex<Option<Teller>>,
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
}

/// What hosts asked of the app and it has not answered, by the number the app knows it by.
#[derive(Default)]
struct Asked {
    waiting: BTreeMap<u64, (Arc<Joint>, u64)>,
    last: u64,
}

impl App {
    fn new(home: PathBuf, hosts: Hosts, given: Given) -> Self {
        let projects = Projects::new(ProjectConfigPolicy::RequireTrust, given);
        let previews = hosts.for_preview();
        let hosts = Arc::new(hosts);
        let index = Arc::default();
        Self {
            library: Library::new(Arc::clone(&hosts), projects.clone()),
            listing: Listing::new(home.clone(), Arc::clone(&index)),
            places: Arc::new(Places::new(home.clone(), index, projects.clone())),
            pulling: Pulling::default(),
            signing: Signing::default(),
            signing_in: SigningIn::default(),
            packing: Packing::default(),
            watching: Watching::default(),
            reading: Reading::new(&home),
            inspecting: Inspecting::default(),
            searching: Searching::default(),
            teller: Mutex::default(),
            browsing: Browsing::default(),
            widgets: servo_agent_plugin_widgets::Library::new(Arc::new(
                crate::widgets::Host::default(),
            )),
            #[cfg(feature = "voice")]
            voicing: voicing::Voicing::new(std::env::current_exe().ok()),
            home,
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
        let mut writing = std::pin::pin!(self.out.write_to(output));
        let read = tokio::select! {
            read = self.read(Reader::new(input, MESSAGE_MOST)) => read,
            // It takes nothing any more, so it is gone.
            _ = &mut writing => return Ok(()),
        };
        // Without a word before the end, the hosts see their connections end with this process
        // and take the app for lost.
        if matches!(read, Ok(true)) {
            let links = std::mem::take(&mut self.open().links);
            futures::future::join_all(links.values().map(|link| link.leave(false))).await;
        }
        self.out.close();
        let _ = tokio::time::timeout(LETS_GO, writing).await;
        read.map(drop)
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
            ListSessions::METHOD => self.run(id, params, |app, asked: ListSessions| async move {
                app.listing.page(asked).await.map_err(refusal)
            }),
            WatchSessions::METHOD => self.run(id, params, |app, _: WatchSessions| async move {
                app.listing.watch(&app.out).await.map_err(refusal)
            }),
            ReadSession::METHOD => self.run(id, params, |app, asked: ReadSession| async move {
                app.reading.page(asked).await.map_err(refusal)
            }),
            ReadEvents::METHOD => self.run(id, params, keeping::events),
            ReadSessionBlob::METHOD => {
                self.run(id, params, |app, asked: ReadSessionBlob| async move {
                    app.reading.blob(asked).await.map_err(refusal)
                })
            }
            OpenSession::METHOD => match read::<OpenSession>(params) {
                Ok(asked) => drop(tokio::spawn(Arc::clone(self).open_session(id, asked))),
                Err(error) => self.refuse(id, &error),
            },
            CloseSession::METHOD => {
                let closed = read::<CloseSession>(params)
                    .and_then(|asked| Ok((self.close(&asked.handle)?, asked.end)));
                match closed {
                    Ok((link, end)) => self.begin(id, async move {
                        link.leave(end).await;
                        Ok(EmptyResult::new())
                    }),
                    Err(error) => self.refuse(id, &error),
                }
            }
            PresentSession::METHOD => self.run(id, params, opening::present),
            TellOwner::METHOD => self.run(id, params, keeping::tell),
            StopSession::METHOD => self.run(id, params, |_, asked: StopSession| async move {
                let stopped = stopping::stop(&asked.id).await;
                stopped.map_err(|fail| failure(&fail))?;
                Ok(EmptyResult::new())
            }),
            SearchSessions::METHOD => self.run(id, params, keeping::search),
            RenameSession::METHOD => self.run(id, params, keeping::rename),
            SeeSession::METHOD => self.run(id, params, keeping::seen),
            KeepSession::METHOD => self.run(id, params, keeping::keep),
            ArchiveSession::METHOD => self.run(id, params, keeping::archive),
            PinSession::METHOD => self.run(id, params, keeping::pin),
            StartFromPull::METHOD => self.run(id, params, keeping::started_from),
            ReadCard::METHOD => self.run(id, params, card::read),
            ReadDeletion::METHOD => self.run(id, params, keeping::deletion),
            DeleteSession::METHOD => self.run(id, params, keeping::delete),
            MakeProject::METHOD => self.run(id, params, projecting::make),
            MoveToWorktree::METHOD => self.run(id, params, branching::relocate),
            ExportSession::METHOD => self.run(id, params, keeping::export),
            ForkSession::METHOD => self.run(id, params, keeping::fork),
            ReadForkChanges::METHOD => self.run(id, params, keeping::fork_changes),
            ReadForkFile::METHOD => self.run(id, params, keeping::fork_file),
            TakeFork::METHOD => self.run(id, params, keeping::take),
            UntakeFork::METHOD => self.run(id, params, keeping::untake),
            ListProviders::METHOD => self.run(id, params, providing::list),
            ListChoices::METHOD => self.run(id, params, providing::choices),
            CheckProvider::METHOD => self.run(id, params, providing::check),
            AddProvider::METHOD => self.run(id, params, providing::add),
            SetProviderKey::METHOD => self.run(id, params, providing::set_key),
            ListReviewers::METHOD => self.run(id, params, providing::reviewers),
            RemoveProvider::METHOD => self.run(id, params, providing::remove),
            TestProvider::METHOD => self.run(id, params, providing::test),
            ListModels::METHOD => self.run(id, params, providing::models),
            SetDefaultModel::METHOD => self.run(id, params, providing::set_default),
            ListWorkspaces::METHOD => self.run(id, params, workspaces::list),
            SetWorkspace::METHOD => self.run(id, params, workspaces::set),
            CreateWorkspace::METHOD => self.run(id, params, workspaces::create),
            FindReferences::METHOD => self.run(id, params, pulling::references),
            ListPulls::METHOD => self.run(id, params, pulling::list),
            ListOpenPulls::METHOD => self.run(id, params, pulling::list_open),
            ReadPull::METHOD => self.run(id, params, pulling::read),
            ListPullChoices::METHOD => self.run(id, params, pulling::choices),
            ChangePull::METHOD => self.run(id, params, pulling::change),
            ReadCheckLog::METHOD => self.run(id, params, pulling::log),
            RerunCheck::METHOD => self.run(id, params, pulling::rerun),
            ReadGitHub::METHOD => self.run(id, params, signing::status),
            SignInToGitHub::METHOD => self.run(id, params, signing::sign_in),
            CancelGitHubSignIn::METHOD => self.run(id, params, signing::cancel),
            SignOutOfGitHub::METHOD => self.run(id, params, signing::sign_out),
            ListBranches::METHOD => self.run(id, params, branching::list),
            SwitchBranch::METHOD => self.run(id, params, branching::switch),
            ListFolders::METHOD => self.run(id, params, workspaces::folders),
            OpenFolder::METHOD => self.run(id, params, workspaces::open),
            TrustFolder::METHOD => self.run(id, params, opening::trust),
            ListFiles::METHOD => self.run(id, params, files::list),
            FindFiles::METHOD => self.run(id, params, files::find),
            ReadFile::METHOD => self.run(id, params, files::read),
            WriteFile::METHOD => self.run(id, params, files::write),
            AttachFile::METHOD => self.run(id, params, files::attach),
            WatchFiles::METHOD => self.run(id, params, files::watch),
            ReadAppSettings::METHOD => self.run(id, params, settings::app),
            ListSettings::METHOD => self.run(id, params, settings::list),
            SetSetting::METHOD => self.run(id, params, settings::set),
            UnsetSetting::METHOD => self.run(id, params, settings::unset),
            ListPrompts::METHOD => self.run(id, params, settings::prompts),
            AddPrompt::METHOD => self.run(id, params, settings::add_prompt),
            ReadUsage::METHOD => self.run(id, params, settings::used),
            ReadStorage::METHOD => self.run(id, params, settings::stored),
            TrimRequest::METHOD => self.run(id, params, settings::trim),
            RunDoctor::METHOD => self.run(id, params, settings::examine),
            ReadChangelog::METHOD => self.run(id, params, settings::changelog),
            OpenRecords::METHOD => self.run(id, params, inspecting::open),
            ReadRecords::METHOD => self.run(id, params, inspecting::read),
            FindRecords::METHOD => self.run(id, params, inspecting::find),
            CloseRecords::METHOD => self.run(id, params, inspecting::close),
            #[cfg(feature = "voice")]
            ReadVoice::METHOD => self.run(id, params, voicing::status),
            #[cfg(feature = "voice")]
            InstallVoice::METHOD => self.run(id, params, voicing::install),
            #[cfg(feature = "voice")]
            RemoveVoice::METHOD => self.run(id, params, voicing::remove),
            #[cfg(feature = "voice")]
            StartVoice::METHOD => self.run(id, params, voicing::start),
            #[cfg(feature = "voice")]
            StopVoice::METHOD => self.run(id, params, voicing::stop),
            #[cfg(feature = "voice")]
            CancelVoice::METHOD => self.run(id, params, voicing::cancel),
            #[cfg(not(feature = "voice"))]
            ReadVoice::METHOD => {
                self.answer(
                    id,
                    Ok(servo_agent_sdk::protocol::rpc::VoiceState::Unsupported),
                );
            }
            AdmitBrowser::METHOD => self.run(id, params, browsing::admit),
            ReadBrowserTabs::METHOD => self.run(id, params, browsing::tabs::read),
            KeepBrowserTabs::METHOD => self.run(id, params, browsing::tabs::keep),
            TakeDownload::METHOD => self.run(id, params, browsing::downloads::take),
            ReadBrowserProjects::METHOD => self.run(id, params, browsing::profiles::read),
            ForgetBrowserSite::METHOD => self.run(id, params, browsing::profiles::forget),
            ClearBrowser::METHOD => self.run(id, params, browsing::profiles::clear),
            ListAgents::METHOD => self.run(id, params, agents::list),
            ReadAgent::METHOD => self.run(id, params, agents::read),
            WriteAgent::METHOD => self.run(id, params, agents::write),
            DeleteAgent::METHOD => self.run(id, params, agents::delete),
            ListPackages::METHOD => self.run(id, params, packing::list),
            FindPackage::METHOD => self.run(id, params, packing::find),
            FindPackageUpdate::METHOD => self.run(id, params, packing::find_update),
            ApprovePackage::METHOD => self.run(id, params, packing::approve),
            ChangePackage::METHOD => self.run(id, params, packing::set),
            RemovePackage::METHOD => self.run(id, params, packing::remove),
            ListMcpServers::METHOD => self.run(id, params, mcp::list),
            CheckMcpServer::METHOD => self.run(id, params, mcp::check),
            SaveMcpServer::METHOD => self.run(id, params, mcp::save),
            RemoveMcpServer::METHOD => self.run(id, params, mcp::remove),
            SignInToMcp::METHOD => self.run(id, params, mcp::sign_in),
            CancelMcpSignIn::METHOD => self.run(id, params, mcp::cancel),
            SignOutOfMcp::METHOD => self.run(id, params, mcp::sign_out),
            ListWidgets::METHOD => self.run(id, params, widgets::list),
            LookAtWidget::METHOD => self.run(id, params, widgets::look),
            TurnOnWidget::METHOD => self.run(id, params, widgets::turn_on),
            SetWidget::METHOD => self.run(id, params, widgets::set),
            RemoveWidget::METHOD => self.run(id, params, widgets::remove),
            _ => {
                let problem = format!("servo rpc has no method {method}");
                self.refuse(id, &RpcError::with_code(UNKNOWN_METHOD, problem));
            }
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
        self.voicing.greet(hello.local_voice);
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
        match read(params) {
            Ok(asked) => self.begin(id, work(Arc::clone(self), asked)),
            // What is wrong is said with the value that is, which can be the key.
            Err(_) if HOLD_A_KEY.contains(&C::METHOD) => {
                let problem = "what to set up could not be read";
                self.refuse(id, &RpcError::with_code(INVALID_PARAMS, problem));
            }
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
    serde_json::from_str(params.get()).map_err(|error| {
        let problem = format!("the parameters could not be read: {error}");
        RpcError::with_code(INVALID_PARAMS, problem)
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
