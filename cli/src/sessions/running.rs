//! Which sessions run now, each in a process of its own.
//!
//! Those processes say so in files, and only the files are read: none of the processes is
//! asked, so the answer comes at once even when one of them hangs.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;
use servo_agent_core::host::{HostError, HostFiles, HostRecord, HostState};
use servo_agent_sdk::{SessionId, SessionMeta, SessionStatus};

use super::status_text;
use crate::args::Fail;

/// The sessions that run now, with what the process of each says.
#[derive(Debug, Default)]
pub(crate) struct Running {
    hosts: BTreeMap<SessionId, HostRecord>,
    /// The sessions that may run too: what their process says could not be read.
    pub(super) unreadable: Vec<(SessionId, HostError)>,
    /// Whether the terminals of this build start such processes. Until they do, a session
    /// that one of them has open is in no file, and keeps the status in its index.
    hosted: bool,
}

impl Running {
    /// The sessions that run under the Servo home `home`.
    pub(crate) fn read(home: &Path) -> Result<Self, HostError> {
        let found = HostFiles::new(home).list()?;
        Ok(Self {
            unreadable: found.unreadable,
            ..Self::of_hosts(found.hosts, crate::host::in_use())
        })
    }

    pub(super) fn of_hosts(hosts: impl IntoIterator<Item = HostRecord>, hosted: bool) -> Self {
        let hosts = hosts.into_iter();
        Self {
            hosts: hosts
                .filter(|host| host.state != HostState::Ending)
                .map(|host| (host.session.clone(), host))
                .collect(),
            unreadable: Vec::new(),
            hosted,
        }
    }

    /// The same without what each session does in words, which can quote its commands.
    pub(super) fn without_lines(mut self) -> Self {
        for host in self.hosts.values_mut() {
            host.line = None;
        }
        self
    }

    pub(super) fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }

    /// What the process of `session` says, if the session runs and is not about to end.
    pub(crate) fn of(&self, session: &SessionId) -> Option<&HostRecord> {
        self.hosts.get(session)
    }

    /// What a listing calls the session of `meta`: what it does while it runs, and how it was
    /// left when that was not in order.
    pub(super) fn status(&self, meta: &SessionMeta) -> &'static str {
        match self.of(&meta.id).map(|host| host.state) {
            Some(HostState::Working) => "working",
            Some(HostState::NeedsYou) => "needs you",
            Some(HostState::Idle | HostState::Ending) => "idle",
            None => match meta.status {
                SessionStatus::Idle | SessionStatus::Active if self.hosted => "",
                status => status_text(status),
            },
        }
    }

    /// What `--json` says of `session` while it runs.
    pub(super) fn now(&self, session: &SessionId) -> Option<Now<'_>> {
        self.of(session).map(|host| Now {
            state: host.state,
            since: &host.since,
            line: host.line.as_deref(),
            agents: host.agents,
            surfaces: host.surfaces,
        })
    }
}

/// Why nobody can say which sessions run.
pub(crate) fn unread(error: &HostError) -> Fail {
    Fail::new(
        format!("the running sessions could not be read: {error}"),
        "check that this folder is yours and closed to everyone else",
    )
}

/// What a running session does, as `--json` has it.
#[derive(Debug, Serialize)]
pub(super) struct Now<'a> {
    state: HostState,
    since: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<&'a str>,
    agents: u32,
    surfaces: u32,
}

#[cfg(test)]
pub(crate) mod tests;
