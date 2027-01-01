//! Opening a session for an app: what has to be asked first, and then its host.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use servo_agent_core::{
    LoadedConfig, PendingSearch, ProjectWalk, SessionStore, StoreError, chats_folder,
};
use servo_agent_plugin_sdk::protocol::rpc::{
    Answers, FolderTrust, Holder, Need, OldHost, OpenSession, OpenedSession, Opening,
    PresentSession, Shown, StartSession, TrustAnswer, TrustFolder, TrustNeed, Which,
};
use servo_agent_plugin_sdk::{
    BrowserLink, CanvasLink, EmptyResult, Error, ErrorCode, GivenAgent, GivenServers,
    ProviderAdmin as _, RpcError, SessionId, SessionLibrary as _, SessionSource, Warning,
    WorktreeChoice,
};

use super::passing::{Raw, Stance};
use super::{App, SESSIONS_MOST, failure, refusal};
use crate::described;
use crate::host::{Asked, Hosts, Start};
use crate::projects::Projects;
use crate::providers::admin::Admin;
use crate::sessions::{self, stopping};
use crate::trust::{Decision, finish_apart, walk_of};

type Result<T> = std::result::Result<T, RpcError>;

/// How long the session of an agent may take to end with the program that had it.
const ENDS_WITHIN: Duration = Duration::from_secs(5);

/// How long a session that is to be deleted may take to end, with a job or an agent that is slow
/// to stop.
const DELETES_WITHIN: Duration = Duration::from_secs(120);

/// How long to wait before it is looked at again.
const NEXT_LOOK: Duration = Duration::from_millis(50);

/// Room for one more session, which is free again when this is dropped.
struct Room<'a>(&'a App);

impl Drop for Room<'_> {
    fn drop(&mut self) {
        self.0.open().opening -= 1;
    }
}

/// A session that was reached and that the app has not heard of yet.
struct Ready {
    opened: OpenedSession,
    stance: Stance,
    host: Raw,
}

/// What is settled of a project that a session can be opened in.
#[derive(Debug, Default)]
pub(super) struct Settled {
    /// Where its files are, for the host.
    pub walk: ProjectWalk,
    /// The search of the whole project that is left until the session is open.
    pub search: Option<PendingSearch>,
    warning: Option<Warning>,
}

impl Settled {
    fn of(loaded: &LoadedConfig, warning: Option<Warning>) -> Self {
        Self {
            walk: walk_of(loaded),
            search: loaded.sources().pending_search(),
            warning,
        }
    }
}

impl App {
    /// Open the session that call `id` of the app is about, and answer it.
    pub(super) async fn open_session(self: Arc<Self>, call: u64, asked: OpenSession) {
        match self.reach(asked).await {
            Ok(Ok(Ready {
                opened,
                stance,
                host,
            })) => {
                let handle = opened.handle.clone();
                // The app has to know the handle before it hears of the session.
                self.opened(handle, stance, host, || {
                    self.answer(call, Ok(Opening::Opened(opened)));
                });
            }
            Ok(Err(need)) => self.answer(call, Ok(Opening::Needs(need))),
            Err(error) => self.refuse(call, &error),
        }
    }

    async fn reach(&self, asked: OpenSession) -> Result<std::result::Result<Ready, Need>> {
        let _room = self.room()?;
        let servers = match &asked.agent {
            Some(agent) => agent.mcp_servers.clone(),
            None => asked.mcp_servers.unwrap_or_default(),
        };
        let preview = asked.shown == Shown::Preview;
        let hosts = match preview {
            true => &self.previews,
            false => &*self.hosts,
        };
        if let Some(agent) = &asked.agent {
            described::check(agent).map_err(|fail| failure(&fail))?;
            self.alone(hosts, &asked.which).await?;
        }
        let agent = asked.agent.map(GivenAgent::new);
        let mut stop_old = asked.answers.stop_old;
        let (reached, warning, search) = loop {
            let settled = self.settle(hosts, asked.which.clone(), &asked.answers, agent.as_ref());
            let (mut start, warning, search) = match settled.await? {
                Ok(settled) => settled,
                Err(need) => return Ok(Err(need)),
            };
            // For a host that starts. One that runs is given them by the app.
            start.given.servers = GivenServers::from(servers.clone());
            start.given.browser = BrowserLink::from(asked.browser);
            start.given.canvases = CanvasLink::from(asked.canvases);
            start.given.plugins = self.plugins.clone().into();
            let reached = match hosts.open_as::<Raw>(&start, false).await {
                Ok(reached) if reached.session.0.is_compatible() => {
                    break (reached, warning, search);
                }
                Ok(reached) => reached,
                Err(error) => return self.unopened(hosts, &start, error).await,
            };
            let Raw(old) = reached.session;
            let id = old.welcome.session_id.clone();
            let need = OldHost::new(&old.welcome.version, old.welcome.running);
            old.leave();
            if !std::mem::take(&mut stop_old) {
                return Ok(Err(Need::StopOld(need)));
            }
            let stopped = stopping::stop(&id).await;
            stopped.map_err(|fail| failure(&fail))?;
            // What that one had settled about its project is now asked here.
        };
        if let Some(search) = search {
            finish_apart(search);
        }
        let id = reached.session.0.welcome.session_id.clone();
        if !preview {
            // One that cannot be marked is only shown as new for longer.
            let _ = self.library.mark_seen(&id).await;
        }
        let handle = {
            let mut open = self.open();
            open.given += 1;
            format!("s{}", open.given)
        };
        let warnings = warning.into_iter().chain(reached.warnings).collect();
        let opened = OpenedSession::new(&handle, id)
            .with_warnings(warnings)
            .with_notes(reached.notes);
        Ok(Ok(Ready {
            opened,
            stance: Stance {
                on_lost: asked.on_lost,
                reopens: asked.reopens,
                ..Stance::of(asked.shown)
            },
            host: reached.session,
        }))
    }

    /// Take room for a session, unless the app has as many as it may.
    fn room(&self) -> Result<Room<'_>> {
        let mut open = self.open();
        if open.links.len() + open.opening >= SESSIONS_MOST {
            return Err(RpcError::of(
                ErrorCode::TooMany,
                format!("{SESSIONS_MOST} sessions are open already"),
                "close one of them",
            ));
        }
        open.opening += 1;
        Ok(Room(self))
    }

    /// How the session `which` is started, once its project may bring its config, or what the
    /// owner has to be asked first.
    async fn settle(
        &self,
        hosts: &Hosts,
        which: Which,
        answers: &Answers,
        agent: Option<&GivenAgent>,
    ) -> Result<std::result::Result<(Start, Option<Warning>, Option<PendingSearch>), Need>> {
        let described = agent.map(|agent| agent.described().model.clone());
        let (session, dir, new) = match which {
            Which::Id(id) => {
                // Its host has settled everything already.
                if hosts.host_of(&id).await.map_err(refusal)?.is_some() {
                    if agent.is_some() {
                        return Err(in_another_program(&id));
                    }
                    let start = self
                        .library
                        .start_in(Asked::Stored { id, model: None }, None);
                    return Ok(Ok((start, None, None)));
                }
                self.stored(&id).await?;
                let dir = self.library.cwd_of(&id).await.map_err(refusal)?;
                let model = described;
                (Asked::Stored { id, model }, dir, None)
            }
            Which::New(new) => {
                let cwd = self.folder_for(&new).map_err(refusal)?;
                let asked = Asked::New {
                    cwd: Some(cwd.clone()),
                    model: described.or_else(|| new.model.clone()),
                    worktree: new.worktree.clone(),
                    unsaved: false,
                };
                (asked, Some(cwd), Some(new))
            }
            _ => {
                let problem = "this servo does not know such a session".to_owned();
                return Err(refusal(Error::Invalid(problem)));
            }
        };
        if let (Some(agent), Some(dir)) = (agent, &dir)
            && !crate::described::shell::fits(agent.described(), &self.home, dir)
        {
            return Err(refusal(Error::Invalid(format!(
                "the shell of this agent does not work in {}, which is the folder of the session",
                dir.display()
            ))));
        }
        // A folder that is gone is for the host to complain of.
        let Settled {
            walk,
            search,
            warning,
        } = match dir.as_deref().filter(|dir| dir.is_dir()) {
            // Nothing of a project is read for the agent of a program.
            _ if agent.is_some() => Settled::default(),
            None => Settled::default(),
            Some(dir) => match self.trusted(dir, answers.trust.clone()).await? {
                Ok(settled) => settled,
                Err(need) => return Ok(Err(Need::Trust(need))),
            },
        };
        let StartSession {
            effort,
            mode,
            base,
            purpose,
            read_only,
            only_command,
            handed_off_from,
            ..
        } = new.unwrap_or_default();
        let mut start = Start {
            effort,
            permissions: mode,
            base,
            purpose,
            read_only_if_held: read_only,
            only_command,
            handed_off_from,
            source: Some(SessionSource::App),
            walk,
            ..self.library.start_in(session, dir.as_deref())
        };
        start.given.agent = agent.cloned();
        Ok(Ok((start, warning, search)))
    }

    /// Delete the session `id`, once its host has ended.
    pub(super) async fn delete_ended(&self, id: &SessionId) -> Result<()> {
        let give_up = Instant::now() + DELETES_WITHIN;
        while self.hosts.holder(id).await.map_err(refusal)?.is_some() && Instant::now() < give_up {
            tokio::time::sleep(NEXT_LOOK).await;
        }
        match self.stored(id).await {
            // One in which nothing was said is gone with its host.
            Err(RpcError {
                data: Some(data), ..
            }) if data.code == ErrorCode::NotFound => return Ok(()),
            there => there?,
        }
        let deletion = self.library.deletion(id).await.map_err(refusal)?;
        self.library.delete(&deletion).await.map_err(refusal)?;
        Ok(())
    }

    /// Fail when the session `which` runs already, which is another program's then: the
    /// commands of its agent run in one. One that is ending is waited for.
    async fn alone(&self, hosts: &Hosts, which: &Which) -> Result<()> {
        let Which::Id(id) = which else {
            return Ok(());
        };
        let give_up = Instant::now() + ENDS_WITHIN;
        while hosts.host_of(id).await.map_err(refusal)?.is_some() {
            if Instant::now() >= give_up {
                return Err(in_another_program(id));
            }
            tokio::time::sleep(NEXT_LOOK).await;
        }
        Ok(())
    }

    /// Where the session `new` is started. A chat gets a folder of its own below that.
    fn folder_for(&self, new: &StartSession) -> std::result::Result<PathBuf, Error> {
        match (&new.cwd, new.chat) {
            (None, true) if matches!(new.worktree, WorktreeChoice::New(_)) => {
                Err(Error::Invalid("a chat cannot have a worktree".to_owned()))
            }
            _ if new.base.is_some() && !matches!(new.worktree, WorktreeChoice::New(_)) => {
                let problem = "only a new worktree has a base".to_owned();
                Err(Error::Invalid(problem))
            }
            (None, true) => Ok(chats_folder(&self.home)),
            (Some(cwd), false) if cwd.is_absolute() && cwd.is_dir() => Ok(cwd.clone()),
            (Some(cwd), false) => Err(Error::Invalid(no_folder(cwd))),
            _ => Err(Error::Invalid(
                "a new session has either cwd or chat: true".to_owned(),
            )),
        }
    }

    /// Fail unless a session `id` is stored.
    pub(super) async fn stored(&self, id: &SessionId) -> Result<()> {
        let (store, wanted) = (SessionStore::new(&self.home), id.clone());
        let found = tokio::task::spawn_blocking(move || store.resolve(wanted.as_str())).await;
        match found {
            Ok(Ok(found)) if found == *id => Ok(()),
            Ok(Ok(_) | Err(StoreError::NotFound(_))) => Err(RpcError::of(
                ErrorCode::NotFound,
                format!("there is no session {id}"),
                "sessions.list has those there are",
            )),
            Ok(Err(error)) => Err(failure(&sessions::fail(error))),
            Err(error) => Err(refusal(Error::Other(error.to_string()))),
        }
    }

    /// Settle what the project of `dir` may bring, by what the owner replied.
    async fn trusted(
        &self,
        dir: &Path,
        reply: Option<TrustAnswer>,
    ) -> Result<std::result::Result<Settled, TrustNeed>> {
        let (projects, dir) = (self.projects.clone(), dir.to_path_buf());
        let settled = tokio::task::spawn_blocking(move || trusted(&projects, &dir, reply)).await;
        settled.unwrap_or_else(|error| Err(refusal(Error::Other(error.to_string()))))
    }

    /// What to answer when the session of `start` could not be opened.
    async fn unopened(
        &self,
        hosts: &Hosts,
        start: &Start,
        error: Error,
    ) -> Result<std::result::Result<Ready, Need>> {
        let dir = match &start.session {
            Asked::Stored { id, .. } => {
                if matches!(error, Error::Locked(_)) {
                    let pid = hosts.holder(id).await.map_err(refusal)?;
                    let pid = pid.filter(|pid| *pid != 0);
                    return Ok(Err(Need::Locked(Holder::new(pid))));
                }
                self.library.cwd_of(id).await.unwrap_or_default()
            }
            Asked::New { cwd, .. } => cwd.clone(),
        };
        // What the owner set up has no part in the agent of a program.
        if start.given.agent.is_some() {
            return Err(refusal(error));
        }
        match Admin::in_folder(dir, &self.projects).needs_setup().await {
            Ok(true) => Ok(Err(Need::Provider)),
            _ => Err(refusal(error)),
        }
    }
}

/// Why no session can be opened at `path`.
fn no_folder(path: &Path) -> String {
    if path.is_absolute() {
        format!("there is no folder {}", path.display())
    } else {
        format!("{} is not a whole path", path.display())
    }
}

/// Ask about the project of a folder as opening a session there does, and open none.
pub(super) async fn trust(app: Arc<App>, asked: TrustFolder) -> Result<FolderTrust> {
    if !asked.path.is_absolute() || !asked.path.is_dir() {
        return Err(refusal(Error::Invalid(no_folder(&asked.path))));
    }
    let settled = app.trusted(&asked.path, asked.answer).await?;
    Ok(FolderTrust::new(settled.err()))
}

pub(super) async fn present(app: Arc<App>, asked: PresentSession) -> Result<EmptyResult> {
    let link = app.link(&asked.handle)?;
    link.present(asked.shown, asked.in_view).await?;
    if asked.shown != Shown::Preview && asked.in_view {
        // As when it is opened: what its work came to is seen now.
        let _ = app.library.mark_seen(&link.session()).await;
    }
    Ok(EmptyResult::new())
}

pub(super) fn trusted(
    projects: &Projects,
    dir: &Path,
    reply: Option<TrustAnswer>,
) -> Result<std::result::Result<Settled, TrustNeed>> {
    let settled = projects.settle_start(dir).map_err(|fail| failure(&fail))?;
    let question = match settled {
        Ok(loaded) => return Ok(Ok(Settled::of(&loaded, None))),
        Err(question) => question,
    };
    let need = question.need();
    let Some(reply) = reply.filter(|reply| reply.digest == need.digest) else {
        return Ok(Err(need));
    };
    let decision = question.answer(reply.accept);
    match decision.map_err(|fail| failure(&fail))? {
        Decision::Continue { loaded, warning } => {
            projects.treat(dir, loaded.sources().project_config);
            Ok(Ok(Settled::of(&loaded, warning)))
        }
        Decision::Quit(_) => Err(RpcError::of(
            ErrorCode::Invalid,
            "the session was not opened, because its project is not trusted",
            "trust the project, or have trust.deny_behavior open it without its config",
        )),
    }
}

fn in_another_program(id: &SessionId) -> RpcError {
    RpcError::of(
        ErrorCode::Invalid,
        format!("the session {id} is open in another program"),
        "close it there first",
    )
}
