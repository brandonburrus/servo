//! `servo session move <id> <dir>`: give a stored session, and its agents,
//! another folder.
//!
//! Only the logs change. Everything that reads a session's folder reads the last
//! `session.moved`, so the rest follows from the record ([ADR-0094]).
//!
//! [ADR-0094]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0094-a-closed-session-can-be-moved.md

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use servo_agent_core::{LockedDir, OpenSession, SessionStore, StoreError};
use servo_agent_sdk::protocol::EventPayload;
use servo_agent_sdk::{PLUGIN_STATE_DIR, SessionId};

use super::{fail, store};
use crate::args::Fail;
use crate::out::Out;
use crate::{assemble, style};

pub(crate) fn run(id: &str, dir: &Path) -> Result<u8, Fail> {
    let (store, cwd) = store()?;
    let mut out = Out::stdout();
    for line in move_session(&store, id, &Path::new(&cwd).join(dir))? {
        out.line(style::stdout(line))?;
    }
    Ok(0)
}

/// Move the session `id` names to `dir`, and answer what to tell the person.
fn move_session(store: &SessionStore, id: &str, dir: &Path) -> Result<Vec<String>, Fail> {
    let session = store.resolve(id).map_err(fail)?;
    let to = folder(dir)?;
    move_held(store, held(store, &session)?, &to)
}

/// The session and every session below it, locked, with nothing left running. The session
/// comes first.
///
/// Every lock is taken before anything is written, and held until the last write, so nothing
/// opens a session half way through its move.
pub(crate) fn held(store: &SessionStore, session: &SessionId) -> Result<Vec<LockedDir>, Fail> {
    let tree = locked_tree(store, session)?;
    match tree.iter().find(|locked| !settle(locked)) {
        None => Ok(tree),
        Some(locked) => Err(Fail::new(
            format!(
                "a command session {} left running could not be settled, so it is not moved",
                locked.id()
            ),
            "stop what it left running, then move the session again",
        )),
    }
}

/// Move the session that `tree` has first to the folder `to`, with the others in it.
pub(crate) fn move_held(
    store: &SessionStore,
    tree: Vec<LockedDir>,
    to: &str,
) -> Result<Vec<String>, Fail> {
    let mut tree = tree.into_iter();
    let top = tree.next().expect("the session itself is first");
    let session = top.id().clone();
    let top = opened(top)?;
    let meta = top.meta();
    if let Some(parent) = &meta.parent_id {
        return Err(Fail::new(
            format!("{session} is an agent of session {parent}, and moves with it"),
            format!("run servo session move {parent} <dir>"),
        ));
    }
    let from = meta.cwd;
    if from == *to {
        return Ok(vec![format!("{session} is already in {to}.")]);
    }
    // Before the log says so: a history that names no checkout is of this one.
    remember_checkout(top.dir(), &from)?;
    let mut said = Vec::new();
    for locked in tree {
        let agent = locked.id().clone();
        let open = match opened(locked) {
            Ok(open) => open,
            Err(problem) => {
                said.push(format!(
                    "Agent session {agent} stays where it is: {}",
                    problem.message()
                ));
                continue;
            }
        };
        let Some(target) = place_under(&open, &from, to) else {
            continue;
        };
        if !Path::new(&target).is_dir() {
            said.push(format!(
                "Agent session {agent} stays in {}: there is no {target}.",
                open.meta().cwd
            ));
            continue;
        }
        remember_checkout(open.dir(), &open.meta().cwd)?;
        store.record_move(open, &target).map_err(fail)?;
    }
    // Last, so that the same command finishes a move that a crash cut short.
    store.record_move(top, to).map_err(fail)?;
    said.insert(0, format!("Moved {session} from {from} to {to}."));
    Ok(said)
}

/// Stop what a killed process left running of `session` and its agents, and say whether all
/// of it is stopped.
pub(super) fn settle_tree(store: &SessionStore, session: &SessionId) -> Result<bool, Fail> {
    match locked_tree(store, session) {
        Ok(tree) => Ok(tree.iter().filter(|locked| !settle(locked)).count() == 0),
        // Whoever opened it again meanwhile has seen to it.
        Err(_) if matches!(store.holder(session), Ok(Some(_))) => Ok(true),
        Err(error) => Err(error),
    }
}

/// Stop what a killed process left running of a session, and say whether all of it is.
pub(crate) fn settle(locked: &LockedDir) -> bool {
    let (_, _, unsettled, recovery) = crate::run::reconcile(locked);
    for warning in recovery {
        style::say(style::stderr(format_args!("warning: {}", warning.message)));
    }
    !unsettled
}

/// `dir` as the store spells a session's folder.
fn folder(dir: &Path) -> Result<String, Fail> {
    let hint = "pass the path of a folder that exists";
    let resolved = dir.canonicalize().map_err(|error| {
        let why = match error.kind() {
            std::io::ErrorKind::NotFound => "does not exist".to_owned(),
            _ => format!("cannot be read: {error}"),
        };
        Fail::new(format!("{} {why}", dir.display()), hint)
    })?;
    if !resolved.is_dir() {
        return Err(Fail::new(
            format!("{} is not a folder", dir.display()),
            hint,
        ));
    }
    resolved.into_os_string().into_string().map_err(|path| {
        Fail::new(
            format!("{} is not a UTF-8 path", PathBuf::from(path).display()),
            "move the folder to a path whose name is valid UTF-8",
        )
    })
}

/// The session and every session below it, each locked, the session first.
fn locked_tree(store: &SessionStore, session: &SessionId) -> Result<Vec<LockedDir>, Fail> {
    let mut seen = BTreeSet::from([session.clone()]);
    let mut waiting = vec![session.clone()];
    let mut locked = Vec::new();
    while let Some(id) = waiting.pop() {
        match store.lock_only(&id) {
            Ok(dir) => locked.push(dir),
            // An agent whose session was removed has nothing to move.
            Err(StoreError::NotFound(_)) if &id != session => continue,
            Err(error) => return Err(fail(error)),
        }
        for child in store.children_of(&id).map_err(fail)? {
            if seen.insert(child.clone()) {
                waiting.push(child);
            }
        }
    }
    Ok(locked)
}

/// The log of a locked session, read.
pub(crate) fn opened(locked: LockedDir) -> Result<OpenSession, Fail> {
    let (open, torn) = assemble::scan(locked).map_err(assemble::OpenError::into_fail)?;
    if let Some(warning) = torn {
        style::say(style::stderr(format_args!("warning: {}", warning.message)));
    }
    Ok(open)
}

/// Where an agent in or below `from` goes, or `None` for one that works elsewhere
/// or was already moved by this same move before something cut it short.
fn place_under(agent: &OpenSession, from: &str, to: &str) -> Option<String> {
    let there = |path: &str| {
        let below = Path::new(path).strip_prefix(from).ok()?;
        Some(if below.as_os_str().is_empty() {
            to.to_owned()
        } else {
            Path::new(to).join(below).display().to_string()
        })
    };
    let last = agent
        .events()
        .iter()
        .rev()
        .find_map(|event| match &event.payload {
            EventPayload::SessionMoved { from, to, .. } => Some((from.clone(), to.clone())),
            _ => None,
        });
    // The new folder can be inside the old one, where a moved agent still looks
    // like one to move.
    if last
        .is_some_and(|(was, now)| there(&was).as_deref() == Some(&now) && agent.meta().cwd == now)
    {
        return None;
    }
    there(&agent.meta().cwd)
}

/// Name the checkout of the undo history under `session_dir`, which starts over
/// once the session is in another.
fn remember_checkout(session_dir: &Path, folder: &str) -> Result<(), Fail> {
    let dir = session_dir
        .join(PLUGIN_STATE_DIR)
        .join(servo_agent_plugin_checkpoints::ID);
    servo_agent_plugin_checkpoints::remember_checkout(&dir, Path::new(folder)).map_err(|error| {
        Fail::new(
            format!("the undo history could not be marked: {error}"),
            "check that the session directory is writable, then move the session again",
        )
    })
}

#[cfg(test)]
mod tests;
