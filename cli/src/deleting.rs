//! Deleting a stored session with its agents, for good: what goes and what stays, for the
//! person to agree to, then doing it.
//!
//! All that goes is written down before any of it does. So a crash, or something that
//! cannot be removed now, leaves work for the next start and never half a session.

use servo_agent_core::storage::{self, Contents, Deletes, Deleting, Going, Plan, TrimRefusal};
use servo_agent_core::{LockedDir, SessionStore, StoreError};
use servo_agent_plugin_sdk::{Deletion, Kept, SessionId};

use crate::agent::deleting::{self as outside, Hooks};
use crate::app::{self, Given};
use crate::args::Fail;
use crate::sessions::working::Working;
use crate::sessions::{self, archiving};
use crate::unsaved;

/// How a deletion went.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Gone {
    /// What could not be removed yet.
    pub(crate) left: Vec<String>,
    /// The worktrees that a hook kept, for good.
    pub(crate) kept: Vec<Kept>,
    /// The hooks that failed, and the sessions whose usage was not kept.
    pub(crate) faults: Vec<String>,
}

/// What deleting the session `id` would remove and what stays. It changes nothing.
pub(crate) fn look(
    store: &SessionStore,
    id: &SessionId,
    overrides: &Given,
) -> Result<Deletion, Fail> {
    let contents = contents(store, id)?;
    for member in &contents.sessions {
        if let Some(pid) = store.holder(member).map_err(sessions::fail)? {
            return Err(sessions::fail(StoreError::SessionLocked {
                id: member.clone(),
                pid: Some(pid),
            }));
        }
    }
    planned(store, contents, overrides).map(|(deletion, _)| deletion)
}

/// Delete what `agreed` is about, and say how it went. It is refused
/// when that is not what would go now.
pub(crate) fn delete(
    store: &SessionStore,
    agreed: &Deletion,
    overrides: &Given,
) -> Result<Gone, Fail> {
    let deleting = Deleting::begin(store).map_err(sessions::fail)?;
    let before = contents(store, &agreed.id)?;
    let held: Vec<LockedDir> = before
        .sessions
        .iter()
        .map(|member| store.lock_only(member))
        .collect::<Result<_, _>>()
        .map_err(sessions::fail)?;
    // Read again under the locks, since nothing is added to it from here on.
    let contents = contents(store, &agreed.id)?;
    let (mut now, going) = planned(store, contents, overrides)?;
    // Only what the person has said something in changes this, not a cache.
    now.bytes = agreed.bytes;
    if now != *agreed || going.sessions != before.sessions {
        return Err(Fail::new(
            format!("session {} has changed since you were asked", agreed.id),
            "look again at what goes with it",
        ));
    }
    let mut gone = Gone::default();
    for session in &held {
        unsaved::stop(session, &mut gone.left);
    }
    deleting.write_down(&going).map_err(sessions::fail)?;
    // Nothing opens it any more, and each folder is locked again as it goes.
    drop(held);
    let gone = carry_out(store, &deleting, going, overrides, Hooks::Ask, gone);
    Ok(gone)
}

/// Deletes sessions to free disk space, when the person has set that. One whose work would
/// go with it, or be forgotten, stays.
pub(crate) struct ForSpace<'a> {
    pub(crate) store: &'a SessionStore,
    pub(crate) overrides: &'a Given,
}

impl Deletes for ForSpace<'_> {
    fn plan(&self, contents: Contents) -> Plan {
        let (deletion, going, work) =
            match found(self.store, contents, self.overrides, Hooks::Leave) {
                Ok(found) => found,
                Err(fail) => return Plan::Holds(fail.message()),
            };
        if deletion.only_copy {
            return Plan::Holds("the only copy of uncommitted work, or maybe".to_owned());
        }
        match work {
            Some(work) => Plan::Holds(work),
            None => Plan::Goes(going),
        }
    }

    fn carry_out(&self, deleting: &Deleting<'_>, going: Going) -> Vec<String> {
        let hooks = Hooks::Leave;
        let gone = carry_out(
            self.store,
            deleting,
            going,
            self.overrides,
            hooks,
            Gone::default(),
        );
        gone.faults.into_iter().chain(gone.left).collect()
    }
}

/// Finish the deletions that a crash or an error cut short, and say what still is not.
pub(crate) fn finish(store: &SessionStore) -> Vec<String> {
    let unread = |error: StoreError| vec![format!("a deletion could not be finished: {error}")];
    let deleting = match Deleting::resume(store) {
        Ok(Some(deleting)) => deleting,
        Ok(None) => return Vec::new(),
        Err(error) => return unread(error),
    };
    let unfinished = match deleting.unfinished() {
        Ok(unfinished) => unfinished,
        Err(error) => return unread(error),
    };
    unfinished
        .into_iter()
        .flat_map(|going| {
            let given = Given::default();
            let gone = carry_out(store, &deleting, going, &given, Hooks::Ask, Gone::default());
            let left = gone.left.into_iter().map(|why| {
                format!(
                    "something of a deleted session is still there: {why}; the next servo tries again"
                )
            });
            let kept = gone.kept.into_iter().map(|kept| {
                format!(
                    "the worktree {} of a deleted session stays, because a hook blocked its removal: {}",
                    kept.place, kept.reason
                )
            });
            gone.faults.into_iter().chain(left).chain(kept).collect::<Vec<_>>()
        })
        .collect()
}

/// That the deleted session `id` is in no usage report any more.
pub(crate) fn unkept(id: &SessionId, why: &StoreError) -> String {
    format!("what session {id} used could not be kept, so servo usage leaves it out: {why}")
}

/// Remove all of `going`, and write down again what of it is left.
fn carry_out(
    store: &SessionStore,
    deleting: &Deleting<'_>,
    mut going: Going,
    overrides: &Given,
    hooks: Hooks,
    mut gone: Gone,
) -> Gone {
    for id in &going.sessions {
        match deleting.take_out(id) {
            Ok(None) => {}
            Ok(Some(why)) => gone.faults.push(unkept(id, &why)),
            Err(error) => gone.left.push(format!("session {id}: {error}")),
        }
    }
    outside::remove(store, &mut going, overrides, hooks, &mut gone);
    match forget(store, &going.prompts) {
        Ok(()) => going.prompts.clear(),
        Err(error) => gone
            .left
            .push(format!("its prompts in the history: {error}")),
    }
    let told = match gone.left.is_empty() {
        true => deleting.done(&going),
        false => deleting.write_down(&going),
    };
    gone.left.extend(told.err().map(|error| error.to_string()));
    gone
}

#[cfg(feature = "tui")]
fn forget(store: &SessionStore, prompts: &[String]) -> std::io::Result<()> {
    let home = store.root().parent().unwrap_or(std::path::Path::new("."));
    servo_agent_tui::forget(home, prompts)
}

/// The surface that keeps a history is not in this build.
#[cfg(not(feature = "tui"))]
fn forget(_store: &SessionStore, _prompts: &[String]) -> std::io::Result<()> {
    Ok(())
}

fn contents(store: &SessionStore, id: &SessionId) -> Result<Contents, Fail> {
    storage::contents(store, id).map_err(|refusal| match refusal {
        TrimRefusal::Store(error) => sessions::fail(error),
        refusal => archiving::refused(&refusal),
    })
}

/// What the person is asked about, and what goes when they agree.
fn planned(
    store: &SessionStore,
    contents: Contents,
    overrides: &Given,
) -> Result<(Deletion, Going), Fail> {
    found(store, contents, overrides, Hooks::Ask).map(|(deletion, going, _)| (deletion, going))
}

/// [`planned`], and what of the session's work is in what stays.
fn found(
    store: &SessionStore,
    contents: Contents,
    overrides: &Given,
    hooks: Hooks,
) -> Result<(Deletion, Going, Option<String>), Fail> {
    let id = contents.sessions[0].clone();
    let others = Working::read(store, &contents.sessions).map_err(|why| {
        Fail::new(
            format!("the other sessions could not be read: {why}"),
            "servo session ls shows what is stored",
        )
    })?;
    let home = app::own_home();
    let found = outside::look(&contents, &others, home.as_deref(), overrides, hooks);
    let deletion = Deletion::new(id, contents.last_used)
        .with_title(contents.title)
        .with_messages(contents.messages)
        .with_agents(contents.sessions.len() - 1)
        .with_bytes(contents.bytes)
        .with_kept(contents.kept)
        .with_only_copy(found.only_copy || contents.unreadable)
        .with_stays(found.stays);
    let going = Going {
        sessions: contents.sessions,
        refs: found.refs,
        worktrees: found.worktrees,
        branches: found.branches,
        prompts: contents.prompts,
    };
    Ok((deletion, going, found.work))
}

#[cfg(test)]
pub(crate) mod tests;
