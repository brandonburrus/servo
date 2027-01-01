//! Who works in a folder.
//!
//! Two places say it, and neither says all of it. A session is in the store's listing once it
//! has a first message, and a session that a process of its own runs is in the file of that
//! process from the start. A worktree goes only when nobody works in it by both.

use std::path::{Path, PathBuf};

use servo_agent_core::host::{HostFiles, HostRecord};
use servo_agent_core::{SessionStore, StoreError};
use servo_agent_plugin_sdk::{SessionId, SessionMeta};

use crate::args::Fail;

/// The sessions there are, but for some, with the folder of each.
pub(crate) struct Working {
    stored: Vec<SessionMeta>,
    running: Vec<HostRecord>,
    /// Whether another one runs of which nobody can say where it works.
    has_unknown: bool,
}

impl Working {
    /// All but `besides`.
    pub(crate) fn read(store: &SessionStore, besides: &[SessionId]) -> Result<Self, StoreError> {
        let home = store.root().parent().unwrap_or(Path::new("."));
        // The files first: one that gets its first message meanwhile is in the listing then.
        let found = HostFiles::new(home).list();
        let listed = store.list(None)?;
        let mut stored: Vec<SessionMeta> =
            listed.entries.into_iter().chain(listed.unsaved).collect();
        stored.retain(|meta| !besides.contains(&meta.id));
        let (mut running, has_unknown) = match found {
            Ok(found) => {
                let is_known = |id: &SessionId| {
                    besides.contains(id) || stored.iter().any(|meta| meta.id == *id)
                };
                let has_unknown = found.unreadable.iter().any(|(id, _)| !is_known(id));
                (found.hosts, has_unknown)
            }
            Err(_) => (Vec::new(), true),
        };
        running.retain(|host| !besides.contains(&host.session));
        Ok(Self {
            stored,
            running,
            has_unknown,
        })
    }

    /// The session that works in `path` or below it, with the process that holds it.
    pub(crate) fn holder(
        &self,
        store: &SessionStore,
        path: &Path,
    ) -> Result<Option<(SessionId, u32)>, StoreError> {
        let mut running = self.running.iter();
        if let Some(host) = running.find(|host| host.cwd.starts_with(path)) {
            return Ok(Some((host.session.clone(), host.pid)));
        }
        let mut stored = self.stored.iter();
        while let Some(meta) = stored.find(|meta| Path::new(&meta.cwd).starts_with(path)) {
            match store.holder(&meta.id) {
                Ok(Some(pid)) => return Ok(Some((meta.id.clone(), pid))),
                // One that was removed since it was listed holds nothing.
                Ok(None) | Err(StoreError::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }

    /// [`holder`](Self::holder), for who removes `path` when there is none. A session that may
    /// work there is refused as one that does.
    pub(crate) fn sure_holder(
        &self,
        store: &SessionStore,
        path: &Path,
    ) -> Result<Option<(SessionId, u32)>, Fail> {
        let holder = self.holder(store, path).map_err(super::fail)?;
        if holder.is_none() && self.has_unknown {
            return Err(Fail::new(
                "a session runs of which this Servo can't read where it works",
                "close the sessions that a newer Servo has open, then try again",
            ));
        }
        Ok(holder)
    }

    /// Whether a session needs `path`, running or not: one that works there or below it, or
    /// that was forked from there, or one of which nobody can say. An agent needs it only for
    /// the session it works for.
    pub(crate) fn needs(&self, path: &Path) -> bool {
        self.has_unknown
            || self.running.iter().any(|host| host.cwd.starts_with(path))
            || self
                .stored
                .iter()
                .filter(|meta| meta.parent_id.is_none())
                .any(|meta| {
                    let forked_from = meta.forked_from.as_ref();
                    let source = forked_from.and_then(|from| from.workspace.as_ref());
                    Path::new(&meta.cwd).starts_with(path)
                        || source.is_some_and(|from| Path::new(&from.source).starts_with(path))
                })
    }

    /// Whether a session works in `path` or below it, by where the folders really are, or one
    /// may of which nobody can say.
    pub(crate) fn may_be_in(&self, path: &Path) -> bool {
        let stored = self.stored.iter().map(|meta| PathBuf::from(&meta.cwd));
        let running = self.running.iter().map(|host| host.cwd.clone());
        self.has_unknown
            || stored.chain(running).any(|folder| {
                let real = folder.canonicalize();
                real.unwrap_or(folder).starts_with(path)
            })
    }
}

#[cfg(test)]
mod tests;
