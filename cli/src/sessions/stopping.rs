//! `servo session stop <id>... | --all`: end the sessions that run in processes of their own.
//!
//! A process is killed only when it did not end in time and is known to be the one. The
//! kernel says so once: it is what listens where its file says. From then on the lock on
//! that file does, which is free as soon as the process is gone, so its number is never
//! another process's by then.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use servo_agent_core::connection::{Client, Connected};
use servo_agent_core::host::{HostFiles, HostList, HostRecord, HostState};
use servo_agent_core::{SessionStore, StoreError};
use servo_agent_plugin_sdk::protocol::connection::{ClientKind, Hello, Running, Stop};
use servo_agent_plugin_sdk::{Error, SessionId};
use tokio::task::{JoinSet, block_in_place};
use tokio::time::{Instant, sleep, timeout, timeout_at};

use super::{fail, home, moving, running, store};
use crate::args::Fail;
use crate::host::CHECK_IT;
use crate::out::Out;
use crate::style;
use crate::version::VERSION as SERVO_VERSION;

/// How long a session has to end, before its process is killed.
const PATIENCE: Duration = Duration::from_secs(10);

/// How long a process may take to say that it has a session, and to be gone after it was
/// killed. Both take the system a moment.
const MOMENT: Duration = Duration::from_secs(1);

const NEXT_LOOK: Duration = Duration::from_millis(20);

pub(crate) fn run(ids: &[String], all: bool) -> Result<u8, Fail> {
    let stopping = Stopping::at(&home()?);
    let mut out = Out::stdout();
    let mut code = 0;
    let each = stopping.each(ids, all, |said| match said {
        Ok(line) => out.line(style::stdout(line)),
        Err(why) => {
            why.print();
            code = 2;
            Ok(())
        }
    });
    let runtime = crate::driving_runtime()?;
    crate::see_out("waiting for the sessions to end", || runtime.block_on(each))?;
    Ok(code)
}

/// End the session `id` if it runs, as [`run`] does, for a surface that says so itself.
pub(crate) async fn stop(id: &SessionId) -> Result<(), Fail> {
    let stopping = Stopping::at(&home()?);
    stopping.end(id).await.map(drop)
}

/// End the process `host` if it has nothing to do and nobody is there. Says whether it did.
///
/// Its file can be a moment old, so the process is asked as well.
pub(crate) async fn stop_idle(home: &Path, host: &HostRecord) -> Result<bool, Fail> {
    if host.state != HostState::Idle || host.surfaces > 0 {
        return Ok(false);
    }
    if runs_in(home, host).await != Some(Running::default()) {
        return Ok(false);
    }
    Stopping::at(home).end(&host.session).await.map(|_| true)
}

/// What the process `host` says it has under way, if it answers.
async fn runs_in(home: &Path, host: &HostRecord) -> Option<Running> {
    let stream = Client::dial(home, &host.socket, host.pid).await.ok()?;
    let hello = Hello::new(ClientKind::Script, SERVO_VERSION);
    match timeout(MOMENT, Client::over(stream, hello))
        .await
        .ok()?
        .ok()?
    {
        Connected::Ready { welcome, .. } | Connected::Incompatible { welcome, .. } => {
            Some(welcome.running)
        }
        _ => None,
    }
}

/// Every session that something has open.
pub(crate) struct Open {
    /// Those in processes of their own.
    hosts: Vec<SessionId>,
    /// The others, by the process that has them: a `servo run`, with the agents it started.
    /// The number is 0 while a process has not said which it is.
    held: BTreeMap<u32, Vec<SessionId>>,
}

impl Open {
    pub(crate) fn read(home: &Path) -> Result<Self, Fail> {
        Stopping::at(home).open()
    }

    /// How many there are. An agent's session counts with the one that started it.
    pub(crate) fn len(&self) -> usize {
        self.hosts.len() + self.held.len()
    }
}

/// End every session under `home`, also one that a `servo run` works in, and tell `said` of
/// each as soon as it ended. What does not end in time is killed.
pub(crate) fn stop_all(
    home: &Path,
    mut said: impl FnMut(String) -> Result<(), Fail>,
) -> Result<(), Fail> {
    let stopping = Stopping::at(home);
    let mut left = None;
    let each = async {
        let hosts = stopping.open()?.hosts;
        let hosts: Vec<_> = hosts.iter().map(ToString::to_string).collect();
        let hosts = Stopping::at(home).each(&hosts, false, |ended| match ended {
            Ok(line) => said(line),
            Err(why) => {
                left = Some(why);
                Ok(())
            }
        });
        hosts.await?;
        match left {
            Some(why) => Err(why),
            None => stopping.end_held(&mut said).await,
        }
    };
    let runtime = crate::driving_runtime()?;
    crate::see_out("waiting for the sessions to end", || runtime.block_on(each))
}

/// The one session that `id` starts, whether it is stored or has only just begun to run.
pub(super) fn the_one(id: &str) -> Result<SessionId, Fail> {
    let hosts = HostFiles::new(&home()?).list();
    let hosts = hosts.map_err(|error| running::unread(&error))?;
    named(&store()?.0, id, &sessions_of(hosts))
}

/// Every session that `hosts` have.
fn sessions_of(hosts: HostList) -> Vec<SessionId> {
    let read = hosts.hosts.into_iter().map(|host| host.session);
    let unreadable = hosts.unreadable.into_iter().map(|(session, _)| session);
    read.chain(unreadable).collect()
}

/// The session that `id` starts: a stored one, or one of `running`, which can have
/// nothing in the store yet.
fn named(store: &SessionStore, id: &str, running: &[SessionId]) -> Result<SessionId, Fail> {
    let (mut found, missing) = match store.resolve(id) {
        Ok(session) => (vec![session], None),
        Err(StoreError::Ambiguous { matches, .. }) => (matches, None),
        Err(error @ (StoreError::NotFound(_) | StoreError::Unsaved(_))) => {
            (Vec::new(), Some(error))
        }
        Err(error) => return Err(fail(error)),
    };
    found.extend(
        running
            .iter()
            .filter(|session| {
                let start = session.as_str().get(..id.len());
                start.is_some_and(|start| start.eq_ignore_ascii_case(id))
            })
            .cloned(),
    );
    found.sort();
    found.dedup();
    match (found.len(), missing) {
        (0, Some(missing)) => Err(fail(missing)),
        (1, _) => Ok(found.remove(0)),
        _ => Err(fail(StoreError::Ambiguous {
            prefix: id.to_owned(),
            matches: found,
        })),
    }
}

struct Stopping {
    home: PathBuf,
    store: SessionStore,
    files: HostFiles,
    patience: Duration,
}

impl Stopping {
    fn at(home: &Path) -> Self {
        Self {
            store: SessionStore::new(home),
            files: HostFiles::new(home),
            home: home.to_path_buf(),
            patience: PATIENCE,
        }
    }

    fn open(&self) -> Result<Open, Fail> {
        let hosts = self.files.list().map_err(|error| running::unread(&error))?;
        let theirs: BTreeSet<u32> = hosts.hosts.iter().map(|host| host.pid).collect();
        let hosts = sessions_of(hosts);
        let mut held: BTreeMap<u32, Vec<SessionId>> = BTreeMap::new();
        for entry in fs::read_dir(self.store.root()).into_iter().flatten() {
            let Ok(entry) = entry else { continue };
            let session = SessionId::from(entry.file_name().to_string_lossy().into_owned());
            if hosts.contains(&session) {
                continue;
            }
            match self.store.holder(&session) {
                Ok(None) | Err(StoreError::NotFound(_) | StoreError::InvalidId(_)) => {}
                // An agent of a session in a process of its own.
                Ok(Some(pid)) if theirs.contains(&pid) => {}
                Ok(Some(pid)) => held.entry(pid).or_default().push(session),
                Err(error) => return Err(fail(error)),
            }
        }
        Ok(Open { hosts, held })
    }

    /// End the processes that have sessions and are no hosts. Each is asked as a person who
    /// closes its terminal does, which saves its session.
    async fn end_held(
        &self,
        said: &mut impl FnMut(String) -> Result<(), Fail>,
    ) -> Result<(), Fail> {
        let named_by = Instant::now() + self.patience.min(MOMENT);
        let mut held = self.open()?.held;
        // One that took its session just now writes its number in a moment.
        while held.contains_key(&0) && Instant::now() < named_by {
            sleep(NEXT_LOOK).await;
            held = self.open()?.held;
        }
        let mut asked = Vec::new();
        for (pid, sessions) in held {
            let Some(process) = other_process(pid) else {
                let why = "the process that has it could not be found";
                return Err(not_ended(&sessions[0], why));
            };
            signal(process, Signal::SIGTERM, &sessions[0])?;
            asked.push((pid, process, sessions));
        }
        let give_up = Instant::now() + self.patience;
        for (pid, process, sessions) in asked {
            let ended = self.is_let_go(pid, &sessions, give_up).await?;
            if !ended {
                // It still has the session, so the number is still its own.
                signal(process, Signal::SIGKILL, &sessions[0])?;
                let give_up = Instant::now() + MOMENT;
                if !self.is_let_go(pid, &sessions, give_up).await? {
                    let why = format!("its process {pid} did not end");
                    return Err(not_ended(&sessions[0], &why));
                }
                for session in &sessions {
                    if !block_in_place(|| moving::settle_tree(&self.store, session))? {
                        return Err(not_settled(session));
                    }
                }
            }
            for session in &sessions {
                said(match ended {
                    true => format!("Stopped {session}."),
                    false => self.killed(session),
                })?;
            }
        }
        Ok(())
    }

    /// Wait until the process `pid` has none of `sessions`, and say whether that was before
    /// `give_up`.
    async fn is_let_go(
        &self,
        pid: u32,
        sessions: &[SessionId],
        give_up: Instant,
    ) -> Result<bool, Fail> {
        loop {
            let mut has = false;
            for session in sessions {
                match self.store.holder(session) {
                    Ok(holder) => has |= holder == Some(pid),
                    Err(StoreError::NotFound(_)) => {}
                    Err(error) => return Err(fail(error)),
                }
            }
            if !has || Instant::now() >= give_up {
                return Ok(!has);
            }
            sleep(NEXT_LOOK).await;
        }
    }

    fn killed(&self, session: &SessionId) -> String {
        let patience = self.patience.as_secs_f32();
        format!("Killed {session}, which had not ended after {patience} seconds.")
    }

    /// End the sessions `ids` name, or all that run, at once, and tell `said` of each as
    /// soon as it is known what became of it.
    async fn each(
        self,
        ids: &[String],
        all: bool,
        mut said: impl FnMut(Result<String, Fail>) -> Result<(), Fail>,
    ) -> Result<(), Fail> {
        let hosts = self.files.list().map_err(|error| running::unread(&error))?;
        let mut sessions = BTreeSet::new();
        if all {
            if hosts.hosts.is_empty() && hosts.unreadable.is_empty() {
                return said(Ok("No session is running.".to_owned()));
            }
            sessions.extend(sessions_of(hosts));
        } else {
            let running = sessions_of(hosts);
            for id in ids {
                match named(&self.store, id, &running) {
                    Ok(session) => drop(sessions.insert(session)),
                    Err(why) => said(Err(why))?,
                }
            }
        }
        let stopping = Arc::new(self);
        let mut ending = JoinSet::new();
        for session in sessions {
            let stopping = Arc::clone(&stopping);
            ending.spawn(async move { stopping.end(&session).await });
        }
        while let Some(ended) = ending.join_next().await {
            said(ended.unwrap_or_else(|error| {
                Err(Fail::new(
                    format!("a session could not be ended: {error}"),
                    "this is a bug in servo",
                ))
            }))?;
        }
        Ok(())
    }

    /// End `session`, and answer what to tell the person.
    async fn end(&self, session: &SessionId) -> Result<String, Fail> {
        let Some(host) = self.host_of(session).await? else {
            return Ok(format!("{session} is not running."));
        };
        let give_up = Instant::now() + self.patience;
        // Whether the kernel said that the process is what listens there, and what the host
        // answered when it could not end the session.
        let (mut known, mut refused) = (false, None);
        while self.has(&host)? {
            match timeout_at(give_up, self.ask(&host, &mut known)).await {
                Ok(Asked::Another(why)) => return Err(not_ended(session, &why)),
                Ok(Asked::Refused(why)) => refused = Some(why),
                Ok(Asked::Lost) | Err(_) => {}
                Ok(Asked::Ended) => refused = None,
            }
            if Instant::now() >= give_up {
                if !known {
                    let why = format!("its process {} could not be reached", host.pid);
                    return Err(not_ended(session, &why));
                }
                return self.kill(&host).await;
            }
            sleep(NEXT_LOOK).await;
        }
        match refused {
            None => Ok(format!("Stopped {session}.")),
            Some(why) => Err(Fail::new(
                format!(
                    "session {session} ended, but not as it should: {}",
                    why.message()
                ),
                format!("servo session resume {session} shows what was saved"),
            )),
        }
    }

    /// The host of `session`, or `None` when no process has it.
    ///
    /// One that has it and is no host is an error. A host that starts has the session a
    /// moment before its file says so, and one that ends has it a moment longer.
    async fn host_of(&self, session: &SessionId) -> Result<Option<HostRecord>, Fail> {
        let give_up = Instant::now() + self.patience.min(MOMENT);
        loop {
            if let Some(host) = self.found(session)? {
                return Ok(Some(host));
            }
            let pid = match self.store.holder(session) {
                Ok(None) | Err(StoreError::NotFound(_)) => return Ok(None),
                Ok(Some(pid)) => Some(pid).filter(|pid| *pid != 0),
                Err(error) => return Err(fail(error)),
            };
            if Instant::now() >= give_up {
                return Err(self.held(session, pid));
            }
            sleep(NEXT_LOOK).await;
        }
    }

    fn found(&self, session: &SessionId) -> Result<Option<HostRecord>, Fail> {
        self.files.find(session).map_err(|error| {
            Fail::new(
                format!("session {session} was not stopped: {error}"),
                "stop it with the Servo that runs it",
            )
        })
    }

    /// Whether `host` still runs. Its session can be in the next one already.
    fn has(&self, host: &HostRecord) -> Result<bool, Fail> {
        let now = self.found(&host.session)?;
        Ok(now.is_some_and(|now| (now.pid, &now.socket) == (host.pid, &host.socket)))
    }

    /// Why `session` goes on, which the process `pid` has and no host.
    fn held(&self, session: &SessionId, pid: Option<u32>) -> Fail {
        let stored = self.store.list(None).unwrap_or_default().entries;
        let stored = stored.into_iter().find(|meta| meta.id == *session);
        if let Some(parent) = stored.and_then(|meta| meta.parent_id) {
            return Fail::new(
                format!("{session} is an agent of session {parent}, and ends with it"),
                format!("run servo session stop {parent}"),
            );
        }
        let locked = StoreError::SessionLocked {
            id: session.clone(),
            pid,
        };
        Fail::new(
            format!("{locked}, which servo session stop does not end"),
            "end it where it runs, such as with Ctrl+C",
        )
    }

    /// Ask `host` to end its session, and wait until it has.
    async fn ask(&self, host: &HostRecord, known: &mut bool) -> Asked {
        let stream = match Client::dial(&self.home, &host.socket, host.pid).await {
            Ok(stream) => stream,
            Err(Error::Invalid(why)) => return Asked::Another(why),
            Err(_) => return Asked::Lost,
        };
        *known = true;
        let hello = Hello::new(ClientKind::Script, SERVO_VERSION);
        // Every protocol has the same words for this much.
        let Ok(connected) = Client::over(stream, hello).await else {
            return Asked::Lost;
        };
        let (Connected::Ready { client, .. } | Connected::Incompatible { client, .. }) = &connected
        else {
            return Asked::Lost;
        };
        match client.call(Stop::default()).await {
            Ok(_) => Asked::Ended,
            Err(_) if client.is_lost() => Asked::Lost,
            Err(why) => Asked::Refused(why),
        }
    }

    /// Kill `host`, and stop what it leaves running.
    async fn kill(&self, host: &HostRecord) -> Result<String, Fail> {
        let session = &host.session;
        if self.has(host)? {
            match kill(Pid::from_raw(host.pid.cast_signed()), Signal::SIGKILL) {
                Ok(()) | Err(Errno::ESRCH) => {}
                Err(error) => {
                    let why = format!("its process {} could not be killed: {error}", host.pid);
                    return Err(not_ended(session, &why));
                }
            }
        }
        let give_up = Instant::now() + MOMENT;
        while self.has(host)? && Instant::now() < give_up {
            sleep(NEXT_LOOK).await;
        }
        if !block_in_place(|| moving::settle_tree(&self.store, session))? {
            return Err(not_settled(session));
        }
        Ok(self.killed(session))
    }
}

/// The process `pid`, unless that is this one or no single one: 0 and what is below stand
/// for groups of them, and 1 is the system's.
fn other_process(pid: u32) -> Option<Pid> {
    let process = i32::try_from(pid).ok().filter(|pid| *pid > 1)?;
    (pid != std::process::id()).then(|| Pid::from_raw(process))
}

/// Send `signal` to `process`, which has `session`. One that is gone is no error.
fn signal(process: Pid, signal: Signal, session: &SessionId) -> Result<(), Fail> {
    match kill(process, signal) {
        Ok(()) | Err(Errno::ESRCH) => Ok(()),
        Err(error) => {
            let why = format!("its process {process} could not be stopped: {error}");
            Err(not_ended(session, &why))
        }
    }
}

fn not_settled(session: &SessionId) -> Fail {
    Fail::new(
        format!("session {session} was killed, but not all that it had started"),
        "check whether that is still running, and stop it",
    )
}

/// What came of asking a host to end.
enum Asked {
    Ended,
    /// The host answered, and that it could not end the session.
    Refused(Error),
    /// It is not there, or went before it answered, or does not answer.
    Lost,
    /// What is there is not the host, and why.
    Another(String),
}

/// A session that was left as it is, since its process could not be told to end it, or `why`
/// names another one in its place.
fn not_ended(session: &SessionId, why: &str) -> Fail {
    Fail::new(
        format!("session {session} was not stopped: {why}"),
        CHECK_IT,
    )
}

#[cfg(test)]
mod tests;
