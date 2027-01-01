//! Which sessions another one can reach, and which one an ID means.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use servo_agent_plugin_sdk::protocol::connection::ReadLimits;
use servo_agent_plugin_sdk::{
    Error, NamedSession, OtherSession, OtherState, OthersListed, Result, SessionId, SessionMeta,
};

use super::{Found, is_closed, unread};
use crate::connection::branch_at;
use crate::host::{HostFiles, HostRecord, HostState, one_line};
use crate::session::checkout_of;
use crate::store::{SessionIndex, SessionStore};

/// The fewest characters of an ID that are shown, and that are taken.
const SHOWN: usize = 6;
const LEAST: usize = 4;
/// The most sessions that a list has.
const MOST: usize = 30;
/// The longest title that a list has, in characters.
const TITLE: usize = 60;

/// The most sessions that one name in a message can mean.
const NAMED: usize = 5;

/// What the last look found, because a list asks again with every key.
static KNOWN: LazyLock<SessionIndex> = LazyLock::new(SessionIndex::default);

/// Those that are called `title`, as a list shows it.
fn titled<'a>(title: &str, all: &'a [SessionMeta]) -> impl Iterator<Item = &'a SessionMeta> {
    all.iter().filter(move |meta| {
        let own = meta.title.as_deref().filter(|_| meta.parent_id.is_none());
        own.is_some_and(|own| one_line(own, TITLE) == title)
    })
}

/// Where to look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    /// The repository with all its worktrees, or the folder where there is none.
    Project,
    Everywhere,
}

impl Scope {
    pub(super) fn of(all: bool) -> Self {
        match all {
            true => Self::Everywhere,
            false => Self::Project,
        }
    }
}

pub(super) struct Finder {
    pub(super) store: SessionStore,
    pub(super) hosts: HostFiles,
    /// The session that looks.
    pub(super) this: SessionId,
    pub(super) cwd: PathBuf,
    pub(super) user_home: Option<PathBuf>,
    /// What that one may not read.
    pub(super) closed: ReadLimits,
}

/// What `id` is called in the store under the Servo home `home`.
pub(crate) fn title_of(home: &Path, id: &SessionId) -> Option<String> {
    let meta = SessionStore::new(home).listed(id).ok()??;
    meta.title.map(|title| one_line(&title, TITLE))
}

/// The same for the only session of the owner's whose ID begins with `start`.
pub(super) fn title_from_start(home: &Path, start: &str) -> Option<String> {
    let start = start.to_ascii_uppercase();
    let all = SessionStore::new(home).list(None).ok()?.entries;
    let mut fits = all.iter().filter(|meta| {
        meta.parent_id.is_none() && meta.id.as_str().to_ascii_uppercase().starts_with(&start)
    });
    let only = fits.next().filter(|_| fits.next().is_none())?;
    only.title.as_deref().map(|title| one_line(title, TITLE))
}

/// What finishes a name that is being typed.
pub(super) struct Matching {
    /// Newest activity first, each with whether its title names it and no other.
    pub(super) sessions: Vec<(OtherSession, bool)>,
    /// How many more match in other projects, in words, unless none does or they were asked for.
    pub(super) elsewhere: Option<String>,
    /// Whether there is any session at all that could be named.
    pub(super) has_any: bool,
}

impl Finder {
    /// Those whose title has `typed` in it, or whose ID begins with it.
    pub(super) fn matching(&self, typed: &str, scope: Scope) -> Result<Matching> {
        let hosts = self.running()?;
        let all = self.sessions()?;
        let near = self.near(scope, &all);
        let archived = crate::storage::marks(&self.store, &all).archived;
        let fits = |meta: &&SessionMeta| {
            self.unfit(meta, hosts.get(&meta.id), archived.contains(&meta.id))
                .is_none()
        };
        let typed = typed.trim_matches('"').to_lowercase();
        // What is typed is looked at first, because the rest reads files.
        let matches = |meta: &&SessionMeta| {
            let title = meta.title.as_deref();
            let title = title.map(|title| one_line(title, TITLE).to_lowercase());
            title.is_some_and(|title| title.contains(&typed))
                || meta.id.as_str().to_lowercase().starts_with(&typed)
        };
        let is_near = |meta: &&SessionMeta| near.contains(&meta.id);
        let found: Vec<&SessionMeta> = all
            .iter()
            .filter(is_near)
            .filter(matches)
            .filter(fits)
            .take(MOST)
            .collect();
        let sessions = crate::parallel::each(&found, |meta| {
            let session = self.described(meta, hosts.get(&meta.id), &all);
            let title = session.title.as_deref();
            let is_own = title.is_some_and(|title| {
                !title.contains('"') && titled(title, &all).take(2).count() == 1
            });
            (session, is_own)
        });
        let beyond = all.iter().filter(|meta| !is_near(meta)).filter(matches);
        let elsewhere = match beyond.filter(fits).take(MOST + 1).count() {
            0 => None,
            more if more > MOST => Some(format!("over {MOST} more")),
            more => Some(format!("{more} more")),
        };
        let has_any = !found.is_empty() || elsewhere.is_some() || all.iter().any(|it| fits(&it));
        Ok(Matching {
            sessions,
            elsewhere,
            has_any,
        })
    }

    /// Those that a name in a message means: first those of this project, and only where none
    /// is, those of others.
    pub(super) fn named(&self, name: &str, is_id: bool) -> Result<Vec<NamedSession>> {
        let hosts = self.running()?;
        let all = self.sessions()?;
        let near = self.near(Scope::Project, &all);
        let archived = crate::storage::marks(&self.store, &all).archived;
        let start = name.to_ascii_uppercase();
        let named: Vec<&SessionMeta> = match is_id {
            true => all
                .iter()
                .filter(|meta| meta.id.as_str().to_ascii_uppercase().starts_with(&start))
                .collect(),
            false => titled(name, &all).collect(),
        };
        let fits = named.into_iter().filter(|meta| {
            self.unfit(meta, hosts.get(&meta.id), archived.contains(&meta.id))
                .is_none()
        });
        let (here, elsewhere): (Vec<_>, Vec<_>) = fits.partition(|meta| near.contains(&meta.id));
        let is_elsewhere = here.is_empty();
        let named = if is_elsewhere { elsewhere } else { here };
        let described = named.into_iter().take(NAMED).map(|meta| {
            let session = self.described(meta, hosts.get(&meta.id), &all);
            NamedSession::new(session, is_elsewhere)
        });
        Ok(described.collect())
    }

    /// Those that can be asked, newest activity first.
    pub(super) fn list(&self, scope: Scope) -> Result<OthersListed> {
        let hosts = self.running()?;
        let all = self.sessions()?;
        let near = self.near(scope, &all);
        let archived = crate::storage::marks(&self.store, &all).archived;
        let mut open: Vec<&SessionMeta> = all
            .iter()
            .filter(|meta| near.contains(&meta.id))
            .filter(|meta| {
                self.unfit(meta, hosts.get(&meta.id), archived.contains(&meta.id))
                    .is_none()
            })
            .collect();
        let older = open.len().saturating_sub(MOST);
        open.truncate(MOST);
        let sessions = crate::parallel::each(&open, |meta| {
            self.described(meta, hosts.get(&meta.id), &all)
        });
        Ok(OthersListed::new(sessions, older))
    }

    /// The one that `start` is the start of the ID of.
    pub(super) fn find(&self, start: &str, scope: Scope) -> Result<Found> {
        let start = start.to_ascii_uppercase();
        if start.len() < LEAST {
            return Err(Error::Invalid(format!(
                "\"{start}\" is too short: give at least {LEAST} characters of an ID"
            )));
        }
        let all = self.sessions()?;
        let mut fits: Vec<&SessionMeta> = all
            .iter()
            .filter(|meta| meta.id.as_str().to_ascii_uppercase().starts_with(&start))
            .collect();
        if fits.is_empty() {
            return Err(Error::Invalid(format!(
                "no session has an ID that starts with {start}: `session ls` lists them"
            )));
        }
        let hosts = self.running()?;
        let archived = crate::storage::marks(&self.store, &all).archived;
        // An agent has nearly the ID of the session that started it.
        let unfit: Vec<Option<&str>> = fits
            .iter()
            .map(|meta| self.unfit(meta, hosts.get(&meta.id), archived.contains(&meta.id)))
            .collect();
        if unfit.iter().any(Option::is_none) {
            let mut unfit = unfit.iter();
            fits.retain(|_| unfit.next().is_some_and(|why| why.is_none()));
        } else if let [Some(why), ..] = unfit.as_slice() {
            return Err(Error::Invalid(format!("session {start} {why}")));
        }
        let near = self.near(scope, &all);
        if fits.iter().any(|meta| near.contains(&meta.id)) {
            fits.retain(|meta| near.contains(&meta.id));
        } else {
            return Err(Error::Invalid(format!(
                "session {start} is of another project: add --all if the user wants that"
            )));
        }
        let [meta] = fits.as_slice() else {
            let named: Vec<String> = fits
                .iter()
                .map(|meta| {
                    let title = meta.title.as_deref().unwrap_or("untitled");
                    format!("{} ({})", short(meta, &all), one_line(title, TITLE))
                })
                .collect();
            return Err(Error::Invalid(format!(
                "{start} fits several sessions: {}",
                named.join(", ")
            )));
        };
        let host = hosts.get(&meta.id);
        Ok(Found {
            session: self.described(meta, host, &all),
            host: host.cloned(),
        })
    }

    /// Every session there is.
    fn sessions(&self) -> Result<Vec<SessionMeta>> {
        Ok(self.store.list_again(&KNOWN).map_err(unread)?.entries)
    }

    fn near(&self, scope: Scope, all: &[SessionMeta]) -> BTreeSet<SessionId> {
        let cwd = self.cwd.to_string_lossy();
        match scope {
            Scope::Everywhere => all.iter().map(|meta| meta.id.clone()).collect(),
            Scope::Project => SessionStore::of_repository(&cwd, all)
                .map(|meta| meta.id.clone())
                .collect(),
        }
    }

    /// The hosts that run and still take clients.
    fn running(&self) -> Result<BTreeMap<SessionId, HostRecord>> {
        let found = self.hosts.list();
        let found = found.map_err(|error| Error::Other(error.to_string()))?;
        let hosts = found.hosts.into_iter();
        let hosts = hosts.filter(|host| host.state != HostState::Ending);
        Ok(hosts.map(|host| (host.session.clone(), host)).collect())
    }

    /// Why `meta` cannot be asked, when it cannot.
    fn unfit(
        &self,
        meta: &SessionMeta,
        host: Option<&HostRecord>,
        is_archived: bool,
    ) -> Option<&'static str> {
        if meta.id == self.this {
            return Some("is this one");
        }
        if meta.parent_id.is_some() || meta.depth > 0 {
            return Some("is an agent, which answers only the session that started it");
        }
        if is_archived {
            return Some("is archived");
        }
        if host.is_some_and(|host| host.no_messages) {
            return Some("takes no questions: the user turned that off");
        }
        let root = checkout_of(&self.cwd, &self.cwd);
        if is_closed(
            &self.closed,
            Path::new(&meta.cwd),
            &root,
            self.user_home.as_deref(),
        ) {
            return Some("works in a folder that is closed to this one");
        }
        match self.store.begun_by(&meta.id) {
            (Some(_), _) => Some("is the run of an automation"),
            (_, Some(_)) => Some("was opened by a plugin for work of its own"),
            _ => None,
        }
    }

    fn described(
        &self,
        meta: &SessionMeta,
        host: Option<&HostRecord>,
        all: &[SessionMeta],
    ) -> OtherSession {
        let state = match host.map(|host| host.state) {
            Some(HostState::Working) => OtherState::Working,
            Some(HostState::NeedsYou) => OtherState::NeedsUser,
            Some(HostState::Idle | HostState::Ending) => OtherState::Idle,
            None => OtherState::Saved,
        };
        let used = self.store.model_in_use(&meta.id).ok();
        let title = meta.title.as_deref().map(|title| one_line(title, TITLE));
        let branch = branch_at(Path::new(&meta.cwd)).map(|branch| one_line(&branch, TITLE));
        OtherSession::new(meta.id.clone(), short(meta, all), meta.cwd.clone(), state)
            .with_title(title)
            .with_branch(branch)
            .with_tokens(used.and_then(|used| used.used))
    }
}

/// The shortest start of the ID of `meta` that none of the others in `all` has.
fn short(meta: &SessionMeta, all: &[SessionMeta]) -> String {
    let id = meta.id.as_str();
    let shared = |other: &str| {
        let same = id.bytes().zip(other.bytes());
        same.take_while(|(a, b)| a.eq_ignore_ascii_case(b)).count()
    };
    let others = all.iter().filter(|other| other.id != meta.id);
    let most = others.map(|other| shared(other.id.as_str())).max();
    let length = most.map_or(SHOWN, |most| (most + 1).max(SHOWN));
    id.get(..length).unwrap_or(id).to_owned()
}
