//! What git and the disk still have of a session that is deleted: what goes with it, what
//! stays, and removing what goes.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use servo_agent_core::SessionStore;
use servo_agent_core::storage::{Contents, Going, GoingBranch, GoingRef, GoingWorktree};
use servo_agent_plugin_worktree::git::agent::{self, Branch};
use servo_agent_plugin_worktree::git::{self, Checkout};
use servo_agent_sdk::{HookPoint, SessionId, Stays};

use super::{Confined, Ground, ran};
use crate::app::{self, Given};
use crate::args::Fail;
use crate::bare_hooks::{Removal, Said};
use crate::deleting::Gone;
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
    /// The first of `stays` that has work of the session in it, or may have.
    pub(crate) work: Option<String>,
}

/// Whether the `worktree_remove` hooks are asked about a worktree that is to go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hooks {
    /// Somebody asked for the deletion, and is told what a hook says.
    Ask,
    /// Servo is making room by itself, which waits for nobody: a worktree that a hook has
    /// a say in stays.
    Leave,
}

/// Why a worktree is not removed.
struct Kept {
    /// As it follows its name.
    why: String,
    /// Whether work of the session is in it, or nobody can tell.
    work: bool,
}

/// Look for what `contents` left outside the store, whose other sessions work in the
/// folders `others`. It changes nothing.
pub(crate) fn look(
    contents: &Contents,
    others: &[PathBuf],
    home: Option<&Path>,
    overrides: &Given,
    hooks: Hooks,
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
        match keeps(&checkout, others, overrides, hooks) {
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
                let what = format!("{whose}, {}", why.why);
                if why.work && found.work.is_none() {
                    found.work = Some(format!("{what}: {place}"));
                }
                let stays = Stays::new(what);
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
                found.work.get_or_insert_with(|| what.clone());
                found.stays.push(Stays::new(what));
            }
            Err(_) => {
                let what = format!("The branch {}, which git can't read", held.branch);
                found.work.get_or_insert_with(|| what.clone());
                found.stays.push(Stays::new(what));
            }
        }
    }
    found
}

/// Remove what `going` says is outside the store, and take out of it what is done. What
/// has something in it by now stays, and so does a worktree that a hook keeps. Says in
/// `gone` what could not be removed, and what a hook had to say.
pub(crate) fn remove(
    store: &SessionStore,
    going: &mut Going,
    overrides: &Given,
    hooks: Hooks,
    said: &mut Gone,
) {
    let Gone { left, kept, faults } = said;
    let home = app::user_home(&std::env::vars().collect());
    let refs = Refs {
        overrides,
        grounds: RefCell::default(),
    };
    going.refs.retain(|gone| {
        let done = refs.of(&gone.repository, |sandbox| {
            agent::let_go_of(&gone.repository, &gone.name, &gone.commit, sandbox)
        });
        let failed = done.err();
        let named = |why| format!("{} in {}: {why}", gone.name, gone.repository.display());
        left.extend(failed.as_deref().map(named));
        failed.is_some()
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
        if keeps(&checkout, others, overrides, hooks).is_some() {
            return false;
        }
        let named = |why: &dyn fmt::Display| format!("the worktree {}: {why}", gone.path.display());
        let ground = match Ground::of(&gone.repository, overrides, None) {
            Ok(ground) => ground,
            Err(why) => {
                left.push(named(&why));
                return true;
            }
        };
        let removal = Removal {
            path: &gone.path,
            branch: checkout.branch(),
            root: ground.worktrees.resolved_root(),
            cwd: &gone.repository,
        };
        match ground.hooks.may_remove(removal, faults) {
            Said::Go => {}
            Said::Blocked(reason) => {
                kept.push(servo_agent_sdk::Kept::new(
                    shown(&gone.path, home.as_deref()),
                    reason,
                ));
                return false;
            }
            Said::Interrupted => {
                left.push(named(&"its hooks were stopped before they had answered"));
                return true;
            }
        }
        // A hook can take long, and write there.
        if keeps(&checkout, others, overrides, hooks).is_some() {
            return false;
        }
        let holder = |path: &Path| manager::holder_of(store, &[], path);
        let failed = ground.worktrees.remove(&gone.path, false, holder).err();
        left.extend(failed.as_ref().map(|why| named(why)));
        failed.is_some()
    });
    going.branches.retain(|gone| {
        let done = refs.of(&gone.repository, |sandbox| {
            agent::drop_merged(&gone.repository, &gone.name, sandbox)
        });
        let failed = done.err();
        left.extend(
            failed
                .as_deref()
                .map(|why| format!("the branch {}: {why}", gone.name)),
        );
        failed.is_some()
    });
}

/// The folders that the sessions other than `going` work in.
pub(crate) fn folders(store: &SessionStore, going: &[SessionId]) -> Result<Vec<PathBuf>, String> {
    let listed = store.list(None).map_err(|error| error.to_string())?;
    let all = listed.entries.into_iter().chain(listed.unsaved);
    let others = all.filter(|meta| !going.contains(&meta.id));
    Ok(others.map(|meta| PathBuf::from(meta.cwd)).collect())
}

/// Why the linked worktree `checkout` is not removed.
fn keeps(checkout: &Checkout, others: &[PathBuf], overrides: &Given, hooks: Hooks) -> Option<Kept> {
    let main = main_of(checkout);
    let kept = |why: String, work| Some(Kept { why, work });
    let idle = |why: &str| kept(why.to_owned(), false);
    let work = |why: &str| kept(why.to_owned(), true);
    let foreign = || idle("which Servo didn't make");
    let Ok(ground) = Ground::of(&main, overrides, None) else {
        return work("whose project has a config Servo can't read");
    };
    let Some(branch) = checkout.branch() else {
        return work("which is on no branch");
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
        return idle("which another session works in");
    }
    match agent::holds(&checkout.root) {
        Ok(None) => {}
        Ok(Some(what)) => return kept(format!("with {what}"), true),
        Err(_) => return work("which git can't read"),
    }
    match git::unmerged(&main, branch) {
        Ok(commits) if commits.is_empty() => {}
        Ok(_) => return work("with work that isn't merged"),
        Err(_) => return work("which git can't read"),
    }
    match hooks == Hooks::Leave && ground.hooks.has(HookPoint::WorktreeRemove) {
        true => idle("which a worktree_remove hook has a say in"),
        false => None,
    }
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
