//! Deleting the sessions of a run that is not saved: when it ends, and when a start
//! finds one that a crash cut short.
//!
//! A run is judged by the lock of its top session. An agent that has ended holds no
//! lock while the run goes on, so a free lock on any other session says nothing.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use servo_agent_core::{LockedDir, Session, SessionStore, StoreError};
use servo_agent_sdk::{AgentWorktree, EventPayload, Reaped, SessionId};

use crate::app::Given;
use crate::{agent, deleting, run, sessions, style};

/// How long to wait for a session another process holds. It is deleting it too, or only
/// looking whether anybody has it.
const HELD_FOR: Duration = Duration::from_secs(2);

/// Delete every run that is over and was not to be saved, and finish what an earlier
/// deletion left. What the person should know is said on stderr.
///
/// Nothing here fails the command it runs before: what stays is found again by the next
/// one.
///
/// The config of the command that is starting is not used: it is about that command, and
/// what is deleted can be from another project.
pub(crate) fn sweep() {
    say(&sweep_unsaid());
}

/// [`sweep`], giving back what there is to say, for a caller that cannot say it yet.
pub(crate) fn sweep_unsaid() -> Vec<String> {
    // A command that cannot find the store says so itself.
    sessions::store().map_or_else(|_| Vec::new(), |(store, _)| swept(&store))
}

/// Delete the run that started with `top`, which has ended.
pub(crate) fn delete(top: &SessionId, overrides: &Given) {
    say(&match sessions::store() {
        Ok((store, _)) => deleted_once_free(&store, top, overrides)
            .unwrap_or_else(|error| vec![undeleted(&error)]),
        Err(fail) => vec![undeleted(&fail)],
    });
}

pub(crate) fn say(lines: &[String]) {
    for line in lines {
        style::say(style::literal(format_args!("warning: {line}")));
    }
}

fn undeleted(why: &dyn std::fmt::Display) -> String {
    format!(
        "a session that was not to be saved could not be deleted: {why}; the next servo \
         tries again"
    )
}

fn swept(store: &SessionStore) -> Vec<String> {
    let mut said = Vec::new();
    match store.unsaved_runs() {
        Ok(runs) => {
            for run in runs {
                match deleted(store, &run.top, &Given::default()) {
                    Ok(lines) => said.extend(lines),
                    // It is still going, or another process is deleting it.
                    Err(StoreError::SessionLocked { .. }) => {}
                    Err(error) => said.push(undeleted(&error)),
                }
            }
        }
        Err(error) => said.push(undeleted(&error)),
    }
    // Before the trash is emptied, which holds what this takes out.
    said.extend(deleting::finish(store));
    if let Err(error) = store.empty_deleted() {
        said.push(undeleted(&error));
    }
    said
}

/// The same as [`deleted`], for a run that is known to be over, so whoever has its lock
/// lets go of it soon.
fn deleted_once_free(
    store: &SessionStore,
    top: &SessionId,
    overrides: &Given,
) -> Result<Vec<String>, StoreError> {
    let give_up = Instant::now() + HELD_FOR;
    loop {
        match deleted(store, top, overrides) {
            Err(StoreError::SessionLocked { .. }) if Instant::now() < give_up => {
                std::thread::sleep(Duration::from_millis(20));
            }
            answer => return answer,
        }
    }
}

/// Delete the run that started with `top`, and say what of it is still somewhere else.
fn deleted(
    store: &SessionStore,
    top: &SessionId,
    overrides: &Given,
) -> Result<Vec<String>, StoreError> {
    let first = held(store, top)?;
    // Read under the lock, so nothing is added to the run any more.
    let below = store
        .unsaved_runs()?
        .into_iter()
        .find(|run| run.top == *top)
        .map(|run| run.members)
        .unwrap_or_default();
    let mut run = Vec::new();
    for id in &below {
        run.extend(held(store, id)?);
    }
    // Last, because the others are judged by it.
    run.extend(first);

    let mut said = Vec::new();
    for session in &run {
        stop(session, &mut said);
    }
    said.extend(release(store, &run, overrides));
    for session in run {
        let id = session.id().clone();
        // What was found so far is said either way: once a log is gone, nothing else
        // knows of a worktree or a ref that stayed.
        match store.remove(session) {
            Ok(None) => {}
            Ok(Some(why)) => said.push(deleting::unkept(&id, &why)),
            Err(error) => {
                said.push(undeleted(&error));
                // One that left the store is over, whatever of it is still being deleted.
                // One that did not keeps the sessions after it, by which it is judged.
                if !matches!(store.holder(&id), Err(StoreError::NotFound(_))) {
                    break;
                }
            }
        }
    }
    Ok(said)
}

/// The lock on `id`, or nothing when it is already gone or is a session to keep.
fn held(store: &SessionStore, id: &SessionId) -> Result<Option<LockedDir>, StoreError> {
    match store.lock_only(id) {
        // Only a mark of its own gives a session up, not the word of another's.
        Ok(locked) => Ok(locked.is_unsaved().then_some(locked)),
        Err(StoreError::NotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Stop what `session` left running, as a resume would.
pub(crate) fn stop(session: &LockedDir, said: &mut Vec<String>) {
    let (found, _, _, warnings) = run::reconcile(session);
    // Kept for whoever resumes the session, and nobody will.
    drop(Session::take_background_handoff(session.id()));
    said.extend(warnings.into_iter().map(|warning| warning.message));
    said.extend(found.into_iter().filter_map(|found| match found {
        Reaped::Unverified { pid, reason } => Some(format!(
            "a command of a session that is deleted may still be running, as process {pid}: \
             {reason}"
        )),
        _ => None,
    }));
}

/// Let go of what git holds for the agents of `run`, and say what stays.
fn release(store: &SessionStore, run: &[LockedDir], overrides: &Given) -> Vec<String> {
    let mut sources = Vec::new();
    let mut worktrees: Vec<AgentWorktree> = Vec::new();
    for session in run {
        // One that does not read hides only which repositories to look in. The session
        // above it may name the same one.
        for event in store.committed(session.id()).unwrap_or_default() {
            match event.payload {
                EventPayload::SessionCreated { cwd, .. } => sources.push(PathBuf::from(cwd)),
                // An agent that is told more is queued again.
                EventPayload::AgentQueued { spec, .. } => {
                    worktrees.extend(spec.worktree.filter(|held| !knows(&worktrees, held)));
                }
                _ => {}
            }
        }
    }
    sources.extend(worktrees.iter().map(|held| PathBuf::from(&held.source)));
    let ids: Vec<&str> = run.iter().map(|session| session.id().as_str()).collect();
    agent::release(&worktrees, &sources, &ids, overrides)
}

/// Whether `held` is one of `worktrees`. Two repositories can each have a branch of one
/// name.
fn knows(worktrees: &[AgentWorktree], held: &AgentWorktree) -> bool {
    worktrees
        .iter()
        .any(|other| (&other.source, &other.branch) == (&held.source, &held.branch))
}

#[cfg(test)]
mod tests;
