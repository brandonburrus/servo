//! The one place a stored session is forked: `/fork`, `servo session fork`, and `--fork` all
//! come here, so that each gives the fork the same folder ([ADR-0059]).
//!
//! The store copies the conversation. The git work is that of [`Ground`], which the
//! worktrees of agents share.
//!
//! [ADR-0059]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0059-forks-get-a-worktree.md

use std::path::{Path, PathBuf};

use servo_agent_core::{ForkPlace, SessionStore, StoreError};
use servo_agent_plugin_worktree::git::{Checkout, agent};
use servo_agent_sdk::protocol::{EventPayload, ForkWorkspace, ForkedFiles};
use servo_agent_sdk::{AgentWorktree, Forked, SessionId, SessionMeta};

use crate::agent::Ground;
use crate::app::Given;
use crate::args::Fail;
use crate::sessions;
use crate::worktree::refused;

/// What to do when git cannot make the worktree of a fork.
const INSTEAD: &str = "to share the session's folder, fork it with --here";

/// Why a fork was not made.
struct Unforked(Fail);

impl From<StoreError> for Unforked {
    fn from(error: StoreError) -> Self {
        Self(sessions::fail(error))
    }
}

impl From<Fail> for Unforked {
    fn from(fail: Fail) -> Self {
        Self(fail)
    }
}

/// A worktree that was made, until the log of its session is written.
struct Made {
    ground: Ground,
    held: AgentWorktree,
}

/// Copy the session `source` up to the end of `turn`, or of its latest finished turn, into a
/// new one with a worktree of its own. With `here`, or where none can be made, the new one
/// works in the same folder.
pub(crate) fn fork(
    store: &SessionStore,
    source: &SessionId,
    turn: Option<u32>,
    here: bool,
    overrides: &Given,
) -> Result<Forked, Fail> {
    let mut made = None;
    let mut notes = Vec::new();
    let forked = store.fork_placed(source, turn, |id, cwd| {
        let why = match here {
            true => None,
            false => match placed(id, cwd, overrides, &mut made, &mut notes)? {
                Ok(place) => return Ok(Some(place)),
                Err(why) => Some(why),
            },
        };
        if let Some(why) = why {
            let mut note = format!("It works in the same folder as its source, because {why}.");
            if matches!(store.holder(source), Ok(Some(_))) {
                note.push_str(" That session is open, so both now edit the same files.");
            }
            notes.push(note);
        }
        Ok(Some(ForkPlace {
            cwd: cwd.to_owned(),
            workspace: ForkWorkspace::here(cwd),
        }))
    });
    match forked {
        Ok(forked) => Ok(forked.with_notes(notes)),
        Err(Unforked(fail)) => {
            // The log of the fork was not written, and nothing else knows of it.
            if let Some((id, Made { ground, held })) = made {
                ground.unfork(&held, &id);
            }
            Err(fail)
        }
    }
}

/// Make the worktree of the fork `id` of a session that works in `cwd`, or say why there is
/// none to make.
fn placed(
    id: &SessionId,
    cwd: &str,
    overrides: &Given,
    made: &mut Option<(SessionId, Made)>,
    notes: &mut Vec<String>,
) -> Result<Result<ForkPlace, String>, Fail> {
    let folder = Path::new(cwd);
    if let Some(why) = agent::no_worktree_for(folder).map_err(refused)? {
        return Ok(Err(why));
    }
    let ground = Ground::for_fork(folder, overrides)?;
    if !ground.makes_worktrees() {
        return Ok(Err("the worktree plugin is off".to_owned()));
    }
    let failed = |fail: Fail| {
        Fail::new(
            format!("the fork got no worktree: {}", fail.problem()),
            INSTEAD,
        )
    };
    let (held, path, untrusted) = ground.fork(folder, id).map_err(failed)?;
    let (start, branch) = (held.start.clone(), held.branch.clone());
    *made = Some((id.clone(), Made { ground, held }));
    let place = below(folder, &path)
        .and_then(|below| Some((below.to_str()?.to_owned(), path.to_str()?.to_owned())));
    let (at, root) = place.ok_or_else(|| {
        Fail::new(
            format!("the worktree {} is not a UTF-8 path", path.display()),
            "set worktree.root to a path whose name is valid UTF-8",
        )
    })?;
    if let Some(why) = untrusted {
        notes.push(format!(
            "Its worktree is not trusted: {why}. To trust it as it is, run servo trust grant in {root}."
        ));
    }
    Ok(Ok(ForkPlace {
        cwd: at,
        workspace: ForkWorkspace::own(cwd, root, branch, start, ForkedFiles::Now),
    }))
}

/// The folder in the worktree at `root` that is where `cwd` is in its own checkout.
fn below(cwd: &Path, root: &Path) -> Option<PathBuf> {
    let source = Checkout::detect(cwd)?.root;
    let cwd = cwd.canonicalize().ok()?;
    let below = root.join(cwd.strip_prefix(source).ok()?);
    make_below(&below, root);
    // A link there could lead anywhere.
    match below.canonicalize() {
        Ok(real) if real.starts_with(root) => Some(real),
        _ => Some(root.to_path_buf()),
    }
}

/// Make `folder` in the worktree at `root`. One that held only what git ignores is not in
/// the commit.
fn make_below(folder: &Path, root: &Path) {
    // Not through a link, which could lead anywhere.
    let mut at = root.to_path_buf();
    for part in folder.strip_prefix(root).into_iter().flatten() {
        at.push(part);
        if at.is_symlink() || (!at.is_dir() && std::fs::create_dir(&at).is_err()) {
            return;
        }
    }
}

/// The worktree of a fork, as its record has it.
struct Own {
    /// The top of the checkout the source worked in.
    source: PathBuf,
    held: AgentWorktree,
    /// Where it is, or was.
    path: PathBuf,
}

impl Own {
    /// The one `workspace` is about, if the fork got one.
    fn of(workspace: ForkWorkspace) -> Option<Self> {
        let ForkWorkspace {
            source,
            worktree: Some(path),
            branch: Some(branch),
            start: Some(start),
            ..
        } = workspace
        else {
            return None;
        };
        // Its own folder may be gone from a checkout that is still there.
        let source = Checkout::detect(Path::new(&source))
            .map_or_else(|| PathBuf::from(&source), |checkout| checkout.root);
        Some(Self {
            held: AgentWorktree::new(source.to_string_lossy(), branch, start, None),
            source,
            path: PathBuf::from(path),
        })
    }

    /// The one the session `meta` is about works in. One that was moved has left it.
    fn worked_in(meta: &SessionMeta) -> Option<Self> {
        Self::of(meta.forked_from.clone()?.workspace?)
            .filter(|own| Path::new(&meta.cwd).starts_with(&own.path))
    }
}

/// Remove the worktree of the fork `id`, which no session worked in yet, and its branch.
pub(crate) fn drop_worktree(store: &SessionStore, id: &SessionId, overrides: &Given) {
    let made = store.committed(id).ok().and_then(|events| {
        events.into_iter().find_map(|event| match event.payload {
            EventPayload::SessionCreated { forked_from, .. } => forked_from?.workspace,
            _ => None,
        })
    });
    let Some(own) = made.and_then(Own::of) else {
        return;
    };
    // What cannot be removed stays for `servo worktree rm`.
    if let Ok(ground) = Ground::for_fork(&own.source, overrides) {
        ground.unfork(&own.held, id);
    }
}

/// Make the worktree of the fork `meta` is about again, if that is where it works and it is
/// gone. What keeps any other session from its folder is not said here.
pub(crate) fn come_back(meta: &SessionMeta, overrides: &Given) -> Result<(), Fail> {
    let cwd = Path::new(&meta.cwd);
    // Whatever else is there now is not to be written over.
    let Some(own) = Own::worked_in(meta).filter(|own| own.path.symlink_metadata().is_err()) else {
        return Ok(());
    };
    let ground = Ground::for_fork(&own.source, overrides)?;
    ground
        .refork(&own.held, &meta.id, &own.path)
        .map_err(|fail| {
            Fail::new(
                format!(
                    "the worktree of this fork, {}, is gone and could not be made again: {}",
                    own.path.display(),
                    fail.problem()
                ),
                fail.hint().to_owned(),
            )
        })?;
    make_below(cwd, &own.path);
    Ok(())
}

/// Remove the worktree of the fork `id`, which has just closed, if nothing was done in it
/// and no other session needs it. [`come_back`] makes it again.
pub(crate) fn tidy(store: &SessionStore, id: &SessionId, overrides: &Given) {
    let work = || -> Option<()> {
        // Whoever opens it from here on waits for this, or has it already.
        let locked = crate::agent::lock(store, id).ok()?;
        let open = locked.into_session().ok()?;
        let own = Own::worked_in(&open.meta())?;
        let others = store.list(None).ok()?;
        let needed = others.entries.iter().chain(&others.unsaved).any(|other| {
            let source = other
                .forked_from
                .as_ref()
                .and_then(|from| from.workspace.as_ref());
            // An agent is in it for this fork, or for another session that is.
            other.id != *id
                && other.parent_id.is_none()
                && (Path::new(&other.cwd).starts_with(&own.path)
                    || source.is_some_and(|from| Path::new(&from.source).starts_with(&own.path)))
        });
        if !needed {
            // One that cannot be judged stays, for `servo worktree rm`.
            Ground::for_fork(&own.source, overrides)
                .and_then(|ground| ground.end_unused(&own.held, id))
                .ok()?;
        }
        Some(())
    };
    let _ = work();
}

/// What to tell the person about where a fork works, each a label and what it is. Empty for
/// one that shares its source's folder.
pub(crate) fn facts(forked: &Forked) -> Vec<(&'static str, String)> {
    let Some(ForkWorkspace {
        worktree: Some(worktree),
        branch: Some(branch),
        ..
    }) = &forked.from.workspace
    else {
        return Vec::new();
    };
    vec![
        ("Worktree", worktree.clone()),
        ("Branch", branch.clone()),
        ("Files", "as they are now".to_owned()),
    ]
}

#[cfg(test)]
mod tests;
