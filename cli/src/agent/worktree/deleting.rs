//! What git and the disk still have of a session that is deleted: what goes with it, what
//! stays, and removing what goes.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use servo_agent_core::SessionStore;
use servo_agent_core::storage::{Contents, Going, GoingBranch, GoingRef, GoingWorktree};
use servo_agent_plugin_worktree::git::agent::{self, Branch};
use servo_agent_plugin_worktree::git::{self, Checkout};
use servo_agent_sdk::{HookPoint, SessionId, Stays};

use super::{Confined, Ground, ran};
use crate::app::Given;
use crate::args::Fail;
use crate::manager;

/// What is found outside the store of a session that may be deleted.
#[derive(Default)]
pub(crate) struct Found {
    pub(crate) refs: Vec<GoingRef>,
    pub(crate) worktrees: Vec<GoingWorktree>,
    pub(crate) branches: Vec<GoingBranch>,
    pub(crate) stays: Vec<Stays>,
    /// Whether the only copy of some work goes, or it cannot be told.
    pub(crate) only_copy: bool,
}

/// Look for what `contents` left outside the store, whose other sessions work in the
/// folders `others`. It changes nothing.
pub(crate) fn look(
    contents: &Contents,
    others: &[PathBuf],
    home: Option<&Path>,
    overrides: &Given,
) -> Found {
    let mut found = Found::default();
    // By where git keeps it, since a repository has as many folders as it has worktrees.
    let mut repositories: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let agents: Vec<PathBuf> = contents
        .worktrees
        .iter()
        .map(|held| PathBuf::from(&held.source))
        .collect();
    for folder in contents.folders.iter().chain(&agents) {
        if let Some(checkout) = Checkout::detect(folder) {
            let main = main_of(&checkout);
            repositories.entry(checkout.common_dir).or_insert(main);
        }
    }
    let ids: Vec<&str> = contents.sessions.iter().map(SessionId::as_str).collect();
    for repository in repositories.values() {
        match agent::held(repository, &ids) {
            Ok(held) => {
                for held in held {
                    found.only_copy |= held.only_copy;
                    found.refs.push(GoingRef {
                        repository: repository.clone(),
                        name: held.reference,
                        commit: held.commit,
                    });
                }
            }
            Err(_) => found.only_copy = true,
        }
    }

    // The branches of worktrees that stay, which are named with them.
    let mut busy = Vec::new();
    let mut seen = Vec::new();
    for folder in &contents.folders {
        let Some(checkout) = Checkout::detect(folder).filter(Checkout::is_linked) else {
            continue;
        };
        if seen.contains(&checkout.root) {
            continue;
        }
        seen.push(checkout.root.clone());
        let branch = checkout.branch();
        let ours = contents
            .worktrees
            .iter()
            .any(|held| Some(held.branch.as_str()) == branch);
        match keeps(&checkout, others, overrides) {
            None => found.worktrees.push(GoingWorktree {
                repository: main_of(&checkout),
                path: checkout.root,
            }),
            Some(why) => {
                let whose = match ours {
                    true => "An agent's worktree",
                    false => "Its worktree",
                };
                let place = shown(&checkout.root, home);
                let stays = Stays::new(format!("{whose}, {why}"));
                found.stays.push(stays.with_place(Some(place)));
                busy.extend(branch.map(|branch| (main_of(&checkout), branch.to_owned())));
            }
        }
    }

    for held in &contents.worktrees {
        let Some(checkout) = Checkout::detect(Path::new(&held.source)) else {
            // What the agent started from can be there, and nobody can say.
            found.only_copy = true;
            continue;
        };
        let repository = main_of(&checkout);
        if busy.contains(&(repository.clone(), held.branch.clone())) {
            continue;
        }
        match agent::branch(&repository, &held.branch) {
            Ok(Branch::None) => {}
            Ok(Branch::Merged) => found.branches.push(GoingBranch {
                repository,
                name: held.branch.clone(),
            }),
            Ok(Branch::Unmerged) => {
                let what = format!("The branch {}, not merged", held.branch);
                found.stays.push(Stays::new(what));
            }
            Err(_) => {
                let what = format!("The branch {}, which git can't read", held.branch);
                found.stays.push(Stays::new(what));
            }
        }
    }
    found
}

/// Remove what `going` says is outside the store, and take out of it what is done. What
/// has something in it by now stays. Says what could not be removed.
pub(crate) fn remove(store: &SessionStore, going: &mut Going, overrides: &Given) -> Vec<String> {
    let mut left = Vec::new();
    let refs = Refs {
        overrides,
        grounds: RefCell::default(),
    };
    going.refs.retain(|gone| {
        let done = refs.of(&gone.repository, |sandbox| {
            agent::let_go_of(&gone.repository, &gone.name, &gone.commit, sandbox)
        });
        let kept = done.err();
        let named = |why| format!("{} in {}: {why}", gone.name, gone.repository.display());
        left.extend(kept.as_deref().map(named));
        kept.is_some()
    });
    let mut others = None;
    going.worktrees.retain(|gone| {
        let Some(checkout) = Checkout::detect(&gone.path).filter(|at| at.root == gone.path) else {
            return false;
        };
        let others = match &others {
            Some(others) => others,
            None => others.insert(folders(store, &going.sessions)),
        };
        let others = match others {
            Ok(others) => others,
            Err(why) => {
                left.push(format!("the worktree {}: {why}", gone.path.display()));
                return true;
            }
        };
        if keeps(&checkout, others, overrides).is_some() {
            return false;
        }
        let removed = Ground::of(&gone.repository, overrides, None).and_then(|ground| {
            let holder = |path: &Path| manager::holder_of(store, &[], path);
            ground.worktrees.remove(&gone.path, false, holder)
        });
        let kept = removed.err();
        let named = |why: &Fail| format!("the worktree {}: {why}", gone.path.display());
        left.extend(kept.as_ref().map(named));
        kept.is_some()
    });
    going.branches.retain(|gone| {
        let done = refs.of(&gone.repository, |sandbox| {
            agent::drop_merged(&gone.repository, &gone.name, sandbox)
        });
        let kept = done.err();
        left.extend(
            kept.as_deref()
                .map(|why| format!("the branch {}: {why}", gone.name)),
        );
        kept.is_some()
    });
    left
}

/// The folders that the sessions other than `going` work in.
pub(crate) fn folders(store: &SessionStore, going: &[SessionId]) -> Result<Vec<PathBuf>, String> {
    let listed = store.list(None).map_err(|error| error.to_string())?;
    let all = listed.entries.into_iter().chain(listed.unsaved);
    let others = all.filter(|meta| !going.contains(&meta.id));
    Ok(others.map(|meta| PathBuf::from(meta.cwd)).collect())
}

/// Why the linked worktree `checkout` is not removed, as it follows its name.
fn keeps(checkout: &Checkout, others: &[PathBuf], overrides: &Given) -> Option<String> {
    let main = main_of(checkout);
    let foreign = || Some("which Servo didn't make".to_owned());
    let Ok(ground) = Ground::of(&main, overrides, None) else {
        return Some("whose project has a config Servo can't read".to_owned());
    };
    let Some(branch) = checkout.branch() else {
        return Some("which is on no branch".to_owned());
    };
    let made = git::is_servo_branch(&main, branch).unwrap_or(false)
        || agent::branch(&main, branch).is_ok_and(|branch| branch != Branch::None);
    if !made || !ground.worktrees.manages(&checkout.root) {
        return foreign();
    }
    if others.iter().any(|folder| {
        let folder = folder.canonicalize().unwrap_or_else(|_| folder.clone());
        folder.starts_with(&checkout.root)
    }) {
        return Some("which another session works in".to_owned());
    }
    match agent::holds(&checkout.root) {
        Ok(None) => {}
        Ok(Some(what)) => return Some(format!("with {what}")),
        Err(_) => return Some("which git can't read".to_owned()),
    }
    match git::unmerged(&main, branch) {
        Ok(commits) if commits.is_empty() => {}
        Ok(_) => return Some("with work that isn't merged".to_owned()),
        Err(_) => return Some("which git can't read".to_owned()),
    }
    let hooked = ground
        .plugins
        .hooks()
        .iter()
        .any(|hook| hook.point() == HookPoint::WorktreeRemove);
    hooked.then(|| "because a worktree_remove hook runs only in a session".to_owned())
}

/// The main checkout of the repository `checkout` is of. A bare one has none.
fn main_of(checkout: &Checkout) -> PathBuf {
    checkout.main().unwrap_or_else(|| checkout.root.clone())
}

fn shown(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// One such sandbox, or why it could not be made.
type Made = Rc<OnceCell<Result<Confined, Fail>>>;

/// The sandboxes that can write the refs of a repository, each made once and only when
/// there is something to write.
struct Refs<'a> {
    overrides: &'a Given,
    grounds: RefCell<BTreeMap<PathBuf, Made>>,
}

impl Refs<'_> {
    /// Do `work` on the refs of `repository`. There is nothing to do in one that is gone.
    fn of(
        &self,
        repository: &Path,
        work: impl FnOnce(agent::Sandbox<'_>) -> Result<(), git::Refusal>,
    ) -> Result<(), String> {
        if Checkout::detect(repository).is_none() {
            return Ok(());
        }
        let made = self
            .grounds
            .borrow_mut()
            .entry(repository.to_path_buf())
            .or_default()
            .clone();
        work(&|line| {
            let confined = made.get_or_init(|| {
                Ground::of(repository, self.overrides, None)
                    .and_then(|ground| ground.refs(repository))
            });
            ran(confined, line)
        })
        .map_err(|refusal| refusal.problem)
    }
}
