//! The one place a stored session is forked: `/fork`, `servo session fork`, and `--fork` all
//! come here, so that each gives the fork the same folder ([ADR-0059]).
//!
//! The store copies the conversation. The git work is that of [`Ground`], which the
//! worktrees of agents share.
//!
//! [ADR-0059]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0059-forks-get-a-worktree.md

pub(crate) mod take;

use std::path::{Path, PathBuf};

use servo_agent_core::{ForkPlace, ForkPoint, SessionStore, StoreError, is_chat};
use servo_agent_plugin_worktree::git::turns::{self, Snapshot};
use servo_agent_plugin_worktree::git::{Checkout, agent};
use servo_agent_sdk::protocol::{EventPayload, ForkWorkspace, ForkedFiles};
use servo_agent_sdk::{
    AgentWorktree, ChangedFile, ForkFiles, ForkOpts, ForkStart, Forked, PLUGIN_STATE_DIR,
    SessionId, SessionMeta, TurnId,
};

use crate::agent::Ground;
use crate::app::Given;
use crate::args::Fail;
use crate::sessions;
use crate::sessions::working::Working;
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

/// A fork that is asked for.
pub(crate) struct Asked<'a> {
    store: &'a SessionStore,
    source: &'a SessionId,
    opts: &'a ForkOpts,
    overrides: &'a Given,
}

/// How the files are to those the turn left that a fork ends on.
enum Since {
    Same,
    Changed(Vec<ChangedFile>),
    /// Why it is not known, as the end of a sentence.
    Unknown(String),
}

impl<'a> Asked<'a> {
    /// The one `opts` asks for, of the session `source`.
    pub(crate) fn of(
        store: &'a SessionStore,
        source: &'a SessionId,
        opts: &'a ForkOpts,
        overrides: &'a Given,
    ) -> Self {
        Self {
            store,
            source,
            opts,
            overrides,
        }
    }

    /// Copy the session up to the end of the turn, or of its latest finished turn, into a new
    /// one with a worktree of its own. Asked to work here, or where none can be made, the new
    /// one works in the same folder.
    pub(crate) fn fork(&self) -> Result<Forked, Fail> {
        let mut made = None;
        let mut notes = Vec::new();
        let mut turns = Vec::new();
        let forked = self
            .store
            .fork_placed(self.source, self.opts.turn, |id, point| {
                turns.clone_from(&point.turns);
                if is_chat(&point.cwd, self.source) {
                    return Ok(Some(self.chat(id, point)?));
                }
                match self.place(id, point, &mut made, &mut notes)? {
                    Ok(place) => return Ok(Some(place)),
                    Err(None) => {}
                    Err(Some(why)) => notes.push(self.shared(&why)),
                }
                Ok(Some(ForkPlace {
                    cwd: point.cwd.clone(),
                    workspace: ForkWorkspace::here(point.cwd.as_str()),
                }))
            });
        match forked {
            Ok(forked) => {
                if let Err(why) = self.hand_on(&forked.id, &turns) {
                    notes.push(format!(
                        "The files of its earlier turns could not be copied, so a fork of it \
                         cannot start from them: {why}."
                    ));
                }
                Ok(forked.with_notes(notes))
            }
            Err(Unforked(fail)) => {
                // The log of the fork was not written, and nothing else knows of it.
                if let Some((id, Made { ground, held })) = made {
                    ground.unfork(&held, &id);
                }
                Err(fail)
            }
        }
    }

    /// The folder of its own that the fork `id` of a chat gets, with a copy of the files.
    fn chat(&self, id: &SessionId, point: &ForkPoint) -> Result<ForkPlace, Unforked> {
        if self.opts.here || self.opts.files == Some(ForkFiles::Turn) {
            return Err(Unforked(Fail::new(
                "a fork of a chat has a folder of its own, with the files as they are now",
                "leave out --here and --files",
            )));
        }
        let folder = self.store.fork_chat(id, Path::new(&point.cwd))?;
        Ok(ForkPlace {
            cwd: folder.display().to_string(),
            workspace: ForkWorkspace::here(point.cwd.as_str()),
        })
    }

    /// What has to be chosen before [`fork`](Self::fork).
    pub(crate) fn start(&self) -> Result<ForkStart, Fail> {
        let point = self
            .store
            .fork_point(self.source, self.opts.turn)
            .map_err(sessions::fail)?;
        let start = ForkStart::new(point.turn);
        let decided = self.opts.here || self.opts.files.is_some();
        if decided || !point.went_on || is_chat(&point.cwd, self.source) {
            return Ok(start);
        }
        // Without a worktree of its own it has the files as they are, whichever turn it is.
        let Ok(ground) = self.ground(&point)? else {
            return Ok(start);
        };
        Ok(match self.since(&ground, &point)? {
            Since::Same => start,
            Since::Changed(files) => start.with_changed(files),
            Since::Unknown(why) => start.with_unknown(Some(why)),
        })
    }

    /// Where the fork `id` works, or, when that is its source's folder, why if nobody asked
    /// for it.
    fn place(
        &self,
        id: &SessionId,
        point: &ForkPoint,
        made: &mut Option<(SessionId, Made)>,
        notes: &mut Vec<String>,
    ) -> Result<Result<ForkPlace, Option<String>>, Fail> {
        let of_turn = self.opts.files == Some(ForkFiles::Turn);
        if self.opts.here {
            return match of_turn {
                false => Ok(Err(None)),
                true => Err(Fail::new(
                    "a fork that works in its source's folder has the files that are there",
                    "leave out --here or --files turn",
                )),
            };
        }
        let ground = match self.ground(point)? {
            Ok(ground) => ground,
            Err(why) if of_turn => {
                return Err(Fail::new(
                    format!(
                        "the fork cannot start with the files as of turn {}: it would work in \
                         the same folder as its source, because {why}",
                        point.turn
                    ),
                    "leave out --files to fork it there",
                ));
            }
            Err(why) => return Ok(Err(Some(why))),
        };
        let then = self.files(&ground, point)?;
        let folder = Path::new(&point.cwd);
        let failed = |fail: Fail| {
            Fail::new(
                format!("the fork got no worktree: {}", fail.problem()),
                INSTEAD,
            )
        };
        let (held, filled) = ground.fork(folder, id, then.as_ref()).map_err(failed)?;
        let AgentWorktree {
            start,
            branch,
            base,
            ..
        } = held.clone();
        *made = Some((id.clone(), Made { ground, held }));
        let path = &filled.path;
        let place = below(folder, path)
            .and_then(|below| Some((below.to_str()?.to_owned(), path.to_str()?.to_owned())));
        let (cwd, root) = place.ok_or_else(|| {
            Fail::new(
                format!("the worktree {} is not a UTF-8 path", path.display()),
                "set worktree.root to a path whose name is valid UTF-8",
            )
        })?;
        notes.extend(filled.notes());
        let files = match then {
            Some(_) => ForkedFiles::Turn,
            None => ForkedFiles::Now,
        };
        Ok(Ok(ForkPlace {
            cwd,
            workspace: ForkWorkspace::own(point.cwd.as_str(), root, branch, start, files)
                .with_base(base)
                .with_included(filled.included.named()),
        }))
    }

    /// What making its worktree takes, or why there is none to make.
    fn ground(&self, point: &ForkPoint) -> Result<Result<Ground, String>, Fail> {
        let folder = Path::new(&point.cwd);
        if let Some(why) = agent::no_worktree_for(folder).map_err(refused)? {
            return Ok(Err(why));
        }
        let ground = Ground::for_fork(folder, self.overrides)?;
        Ok(match ground.makes_worktrees() {
            true => Ok(ground),
            false => Err("the worktree plugin is off".to_owned()),
        })
    }

    /// The files of the turn that it starts with, or `None` for those of now.
    fn files(&self, ground: &Ground, point: &ForkPoint) -> Result<Option<Snapshot>, Fail> {
        let turn = point.turn;
        let unknown = |why: &str| {
            Fail::new(
                format!("the files as of turn {turn} are not known: {why}"),
                "add --files now to start with the files as they are now",
            )
        };
        match self.opts.files {
            Some(ForkFiles::Turn) => {
                return self
                    .snapshot(ground, point)?
                    .map(Some)
                    .map_err(|why| unknown(&why));
            }
            None if point.went_on => {}
            _ => return Ok(None),
        }
        match self.since(ground, point)? {
            Since::Same => Ok(None),
            Since::Unknown(why) => Err(unknown(&why)),
            Since::Changed(files) => Err(Fail::new(
                match files.len() {
                    1 => format!("1 file has changed since turn {turn}"),
                    count => format!("{count} files have changed since turn {turn}"),
                },
                "add --files turn for the files as of that turn, or --files now",
            )),
        }
    }

    /// Compare the files as they are now with those the turn left.
    fn since(&self, ground: &Ground, point: &ForkPoint) -> Result<Since, Fail> {
        let then = match self.snapshot(ground, point)? {
            Ok(then) => then,
            Err(why) => return Ok(Since::Unknown(why)),
        };
        let changed = ground
            .changed_since(&then, Path::new(&point.cwd))
            .map_err(|fail| {
                Fail::new(
                    format!(
                        "the files could not be compared with those of turn {}: {}",
                        point.turn,
                        fail.problem()
                    ),
                    "add --files turn for the files as of that turn, or --files now",
                )
            })?;
        Ok(match changed.is_empty() {
            true => Since::Same,
            false => Since::Changed(changed),
        })
    }

    /// The files the turn left, or why they are not known.
    fn snapshot(
        &self,
        ground: &Ground,
        point: &ForkPoint,
    ) -> Result<Result<Snapshot, String>, Fail> {
        let state = state(self.store, self.source).map_err(sessions::fail)?;
        let turn = point.turns.last().map_or("", |turn| turn.as_str());
        ground.files_of(&state, Path::new(&point.cwd), turn)
    }

    /// Give the fork `id` what is known of the files of `turns`, so that a fork of it can
    /// start from them.
    fn hand_on(&self, id: &SessionId, turns: &[TurnId]) -> Result<(), String> {
        let folders = state(self.store, self.source).and_then(|from| {
            let to = state(self.store, id)?;
            Ok((from, to))
        });
        let (from, to) = folders.map_err(|error| error.to_string())?;
        let turns: Vec<&str> = turns.iter().map(TurnId::as_str).collect();
        turns::hand_on(&from, &to, &turns).map_err(|error| error.to_string())
    }

    /// What to say of a fork that shares its source's folder because of `why`.
    fn shared(&self, why: &str) -> String {
        let mut note = format!("It works in the same folder as its source, because {why}.");
        if matches!(self.store.holder(self.source), Ok(Some(_))) {
            note.push_str(" That session is open, so both now edit the same files.");
        }
        note
    }
}

/// What the `worktree` plugin keeps for the session `id`.
fn state(store: &SessionStore, id: &SessionId) -> Result<PathBuf, StoreError> {
    let own = Path::new(PLUGIN_STATE_DIR).join(servo_agent_plugin_worktree::ID);
    store.dir(id).map(|dir| dir.join(own))
}

/// The folder in the worktree at `root` that is where `cwd` is in its own checkout.
pub(crate) fn below(cwd: &Path, root: &Path) -> Option<PathBuf> {
    let source = Checkout::detect(cwd)?.root;
    let cwd = cwd.canonicalize().ok()?;
    let below = cwd.strip_prefix(source).ok()?;
    let place = place_in_worktree(below, root, Links::Within);
    Some(place.unwrap_or_else(|| root.to_path_buf()))
}

/// What becomes of a link on the way to a folder in a worktree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Links {
    /// It is followed as long as it stays in the worktree.
    Within,
    /// There is none: even one to the top of the worktree would give more of it.
    Refused,
}

/// The folder `below` in the worktree at `root`, made when it is missing. `None` when there is
/// no such folder, or a link that `links` doesn't have leads elsewhere.
pub(crate) fn place_in_worktree(below: &Path, root: &Path, links: Links) -> Option<PathBuf> {
    if below.as_os_str().is_empty() {
        return Some(root.to_path_buf());
    }
    let folder = root.join(below);
    make_below(&folder, root);
    let (real, root) = (folder.canonicalize().ok()?, root.canonicalize().ok()?);
    let fits = match links {
        Links::Within => real.starts_with(&root),
        Links::Refused => real == root.join(below),
    };
    (fits && real.is_dir()).then_some(real)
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
        let others = Working::read(store, std::slice::from_ref(id)).ok()?;
        if !others.needs(&own.path) {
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
        files,
        ..
    }) = &forked.from.workspace
    else {
        return Vec::new();
    };
    vec![
        ("Worktree", worktree.clone()),
        ("Branch", branch.clone()),
        (
            "Files",
            match files {
                ForkedFiles::Turn => {
                    format!("as they were at the end of turn {}", forked.from.turn)
                }
                _ => "as they are now".to_owned(),
            },
        ),
    ]
}

#[cfg(test)]
mod tests;
