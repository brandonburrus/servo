//! Sessions of another machine in the terminal of this one, over SSH.
//!
//! Protocol: `spec/tech/rpc.md`, "Over SSH". The terminal draws here, with this machine's theme,
//! keys, and clipboard. Everything about a session, from its files to its config, is the other
//! machine's.

mod commands;
mod config;
mod library;
mod link;
mod opening;
mod ssh;

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::connection::OnLost;
use servo_agent_plugin_sdk::protocol::rpc::{
    ListSessions, OpenSession, SessionRow, StartSession, Which,
};
use servo_agent_plugin_sdk::resume::{self, Named};
use servo_agent_plugin_sdk::{
    FrontendHost, Machine, ModelNames, Presentation, ResumeTarget, SessionId,
};

use self::config::Settings;
use self::link::Link;
use self::opening::Far;
use crate::args::{Fail, Reopen, TerminalArgs};
use crate::host::Own;
use crate::manager::Manager;

/// How many sessions are asked for at once while one is looked for.
const PAGE: usize = 200;

/// What the terminal is started with for a session of another machine.
pub(crate) struct Attached {
    pub(crate) machine: Machine,
    /// The stored session that it opens, or nothing for a new one.
    pub(crate) resume: Option<ResumeTarget>,
    /// Whether the person picks one from the list of those there.
    pub(crate) lists: bool,
    far: Far,
}

impl Attached {
    /// Connect to the machine after `--on`, and find the session that `terminal` names there.
    /// Nothing is opened yet, since the owner may have to be asked first.
    pub(crate) async fn to(name: &str, terminal: &TerminalArgs) -> Result<Self, Fail> {
        let (link, welcome) = ssh::connect(name).await?;
        Self::over(link, welcome.user_home, name, terminal).await
    }

    /// [`Self::to`] the machine at the other end of `link`, whose owner has the folder `home`.
    async fn over(
        link: Link,
        home: Option<PathBuf>,
        name: &str,
        terminal: &TerminalArgs,
    ) -> Result<Self, Fail> {
        let folder = terminal.folder.as_deref();
        let folder = folder.map(|folder| there(folder, local_home().as_deref(), home.as_deref()));
        let which = match &terminal.resume {
            None if terminal.lists_there() => None,
            None => Some(Which::New(
                StartSession::new(folder.unwrap_or_default())
                    .with_model(terminal.model.clone())
                    .with_effort(terminal.effort.clone())
                    .with_mode(terminal.permissions)
                    .with_worktree(terminal.worktree.clone())
                    .with_base(terminal.base.clone()),
            )),
            Some(Reopen::Latest) => Some(Which::Id(latest(&link, name, folder).await?)),
            Some(Reopen::Named(words)) => Some(Which::Id(named(&link, name, words).await?)),
        };
        let resume = match &which {
            Some(Which::Id(id)) => Some(ResumeTarget::Id(id.to_string())),
            _ => None,
        };
        let machine = Machine::new(name).with_home(home);
        let lists = which.is_none();
        let far = Far::new(link, name, which.map(asks), terminal);
        Ok(Self {
            machine,
            resume,
            lists,
            far,
        })
    }

    /// What the terminal opens its sessions with. `own` are its commands, and `manager` has the
    /// settings of this machine.
    pub(crate) fn host(
        self,
        own: Own,
        presentation: Presentation,
        names: ModelNames,
        manager: Arc<Manager>,
    ) -> FrontendHost {
        let machine = self.far.connection();
        let far = Arc::new(self.far.shown_as(own, presentation, names));
        FrontendHost::new(far.clone())
            .with_control(far.clone())
            .with_surfaces(far.clone())
            .with_library(far.clone())
            .with_storage(far)
            .with_config(Arc::new(Settings::new(machine, manager)))
    }
}

/// How this terminal opens `which`: as its owner's, and for as long as they like.
fn asks(which: Which) -> OpenSession {
    OpenSession::new(which).with_on_lost(Some(OnLost::Detach))
}

fn local_home() -> Option<PathBuf> {
    std::env::home_dir().filter(|home| home.is_absolute())
}

/// The folder of the other machine that `folder` means. A shell here has already put the home of
/// this machine for `~`, so one in there is the same folder in the `home` there, which is also
/// where a relative one starts.
fn there(folder: &Path, local: Option<&Path>, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return folder.to_owned();
    };
    let in_home = folder.strip_prefix("~").ok();
    let in_home = in_home.or_else(|| folder.strip_prefix(local?).ok());
    let mut whole = home.to_owned();
    // An absolute one takes the place of the home.
    whole.push(in_home.unwrap_or(folder));
    whole
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect()
}

fn unread(error: &servo_agent_plugin_sdk::Error) -> Fail {
    Fail::of(error, "run servo session ls there").exiting(1)
}

/// The page of the sessions there that comes after `after`, or an error to end with.
async fn page(
    link: &Link,
    cwd: Option<PathBuf>,
    after: Option<SessionId>,
) -> Result<(Vec<SessionRow>, bool), Fail> {
    let asked = ListSessions::default()
        .with_cwd(cwd)
        .with_after(after)
        .with_limit(Some(PAGE));
    let listed = link.call(&asked).await.map_err(|error| unread(&error))?;
    Ok((listed.sessions, listed.more))
}

/// Print the sessions of `machine`, the newest first.
pub(crate) async fn list(
    machine: &str,
    only_running: bool,
    archived: bool,
    json: bool,
    limit: Option<usize>,
) -> Result<u8, Fail> {
    let (link, _) = ssh::connect(machine).await?;
    let limit = limit.unwrap_or(usize::MAX);
    let rows = rows(&link, only_running, archived, limit).await?;
    link.says_goodbye();
    crate::sessions::print_there(&rows, json)
}

/// The newest sessions there, `limit` at most.
async fn rows(
    link: &Link,
    only_running: bool,
    archived: bool,
    limit: usize,
) -> Result<Vec<SessionRow>, Fail> {
    let mut rows: Vec<SessionRow> = Vec::new();
    loop {
        let after = rows.last().map(|row| row.meta.id.clone());
        let asked = ListSessions::default()
            .with_archived(archived)
            .with_after(after)
            .with_limit(Some(PAGE));
        let listed = link.call(&asked).await;
        let listed = listed.map_err(|error| unread(&error))?;
        for warning in &listed.warnings {
            crate::sessions::warn(format_args!("{}", warning.message));
        }
        let is_last = !listed.more || listed.sessions.is_empty();
        rows.extend(listed.sessions);
        let found = rows
            .iter()
            .filter(|row| !only_running || row.running.is_some());
        if is_last || found.take(limit).count() == limit {
            break;
        }
    }
    rows.retain(|row| !only_running || row.running.is_some());
    rows.truncate(limit);
    Ok(rows)
}

/// The newest session there, of the checkout around `folder` if one is named. No agent's session
/// is listed, and no archived one.
async fn latest(link: &Link, machine: &str, folder: Option<PathBuf>) -> Result<SessionId, Fail> {
    let (rows, _) = page(link, folder.clone(), None).await?;
    let newest = rows.into_iter().next().map(|row| row.meta.id);
    newest.ok_or_else(|| {
        let place = folder.map(|folder| format!(" in {}", folder.display()));
        Fail::new(
            format!(
                "{machine} has no session to resume{}",
                place.unwrap_or_default()
            ),
            format!("start one with servo --on {machine} --cwd <dir>"),
        )
        .exiting(1)
    })
}

/// The session there that `words` name, by its id or by its title.
async fn named(link: &Link, machine: &str, words: &str) -> Result<SessionId, Fail> {
    let words = words.trim();
    let mut all = Vec::new();
    let mut after = None;
    loop {
        let (rows, more) = page(link, None, after).await?;
        after = rows.last().map(|row| row.meta.id.clone());
        all.extend(rows.into_iter().map(|row| row.meta));
        if !more || after.is_none() {
            break;
        }
    }
    match resume::named(&all, words) {
        // What is not in the list may still be there, such as an archived one.
        Named::Id(id) => Ok(SessionId::from(id.to_owned())),
        Named::Several(matched) => Err(crate::sessions::several(words, &matched)),
        _ => Err(Fail::new(
            format!("no session on {machine} has a title that matches {words:?}"),
            format!("servo session ls --on {machine} shows every session there"),
        )),
    }
}

#[cfg(test)]
mod tests;
