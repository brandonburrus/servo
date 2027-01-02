//! The branches of a project, and moving a session to a worktree of its own.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use servo_agent_core::connection::blob_part;
use servo_agent_core::host::{HostFiles, HostState};
use servo_agent_core::{ProjectConfigPolicy, ProjectRoot, SessionStore, TrustStore, is_chat};
use servo_agent_plugin_sdk::changes::AROUND;
use servo_agent_plugin_sdk::protocol::connection::BlobPart;
use servo_agent_plugin_sdk::protocol::rpc::{
    BranchRow, Branches, EntryKind, FindNamed, FoundNamed, ListBranches, MoveToWorktree,
    MovedToWorktree, Named, NamedBranch, NamedChange, NamedCommit, NamedThing, ReadUncommitted,
    ReadUncommittedContent, ReadUncommittedFile, SwitchBranch, WorktreeRow,
};
use servo_agent_plugin_sdk::{
    AgentWorktree, ChangeSet, Error, ErrorCode, FileDiff, RpcError, SessionId,
};
use servo_agent_plugin_worktree::changes::{uncommitted, uncommitted_content, uncommitted_file};
use servo_agent_plugin_worktree::git::{self, Checkout, agent, named};
use tempfile::TempDir;

use super::projecting::{is_at_work, refuse_busy};
use super::workspaces::{Places, Result, beside, whole};
use super::{App, failure, refusal};
use crate::agent::Ground;
use crate::app::Given;
use crate::forks::below;
use crate::host::Asked;
use crate::sessions::{moving, running, stopping};
use crate::worktree::refused;

fn invalid(problem: impl Into<String>) -> RpcError {
    refusal(Error::Invalid(problem.into()))
}

fn from_git(refusal: git::Refusal) -> RpcError {
    let hint = refusal.hint.unwrap_or_default();
    RpcError::of(ErrorCode::Other, refusal.problem, hint)
}

fn untrusted(root: &Path) -> RpcError {
    RpcError::of(
        ErrorCode::Untrusted,
        format!("the project in {} is not trusted", root.display()),
        "open a session there and trust it first",
    )
}

/// A folder that the app may read, and the checkout around it.
struct Place {
    /// What the app may read from: the checkout, or the folder when that is all it may.
    root: PathBuf,
    checkout: Option<Checkout>,
}

impl Place {
    fn of(places: &Places, folder: &Path) -> Result<Self> {
        let folder = whole(folder)?;
        let folder = folder.canonicalize().map_err(|error| {
            let problem = format!("{} cannot be used: {error}", folder.display());
            RpcError::of(ErrorCode::NotFound, problem, "choose a folder that exists")
        })?;
        let checkout = Checkout::detect(&folder);
        if let Some(checkout) = &checkout
            && places.may_read(&checkout.root)?
        {
            return Ok(Self {
                root: checkout.root.clone(),
                checkout: Some(checkout.clone()),
            });
        }
        // Says why not, when it may not be read either.
        places.browse(&folder)?;
        Ok(Self {
            root: folder,
            checkout,
        })
    }

    fn read(&self, places: &Places, changes: bool) -> Result<Branches> {
        let found = Branches::new(self.root.clone());
        let Some(checkout) = &self.checkout else {
            return Ok(found);
        };
        let top = &checkout.root;
        let rows = git::branches(top).map_err(from_git)?.into_iter();
        let rows = rows.map(|branch| BranchRow::new(branch.name, branch.remote, branch.age));
        let trees = git::list(top).map_err(from_git)?.into_iter();
        let trees = trees.filter(|tree| !tree.main && tree.path != *top && tree.path.is_dir());
        let trees = trees.map(|tree| WorktreeRow::new(tree.path, tree.branch));
        let changed = match changes && places.is_trusted(top) {
            true => Some(git::dirty_files(top, true).map_err(from_git)?.len()),
            false => None,
        };
        Ok(found
            .with_repository(true)
            .with_linked(checkout.is_linked())
            .with_current(checkout.branch().map(str::to_owned))
            .with_branches(rows.collect())
            .with_changed(changed)
            .with_worktrees(trees.collect()))
    }
}

impl Places {
    /// Whether the owner has trusted the project that the checkout `root` is of. What has
    /// changed there since is asked about when a session is opened.
    fn is_trusted(&self, root: &Path) -> bool {
        let Ok(root) = ProjectRoot::resolve(root) else {
            return false;
        };
        let store = TrustStore::at(self.home().join(servo_agent_core::TRUST_FILE));
        // A store that cannot be read trusts nothing.
        let granted = store.grants().unwrap_or_default();
        let main = root.clone().main_checkout();
        let granted = |wanted: &Path| granted.iter().any(|(root, _)| root.as_path() == wanted);
        granted(root.as_path()) || granted(main.as_path())
    }
}

pub(super) async fn list(app: Arc<App>, asked: ListBranches) -> Result<Branches> {
    let places = Arc::clone(&app.places);
    beside(move || Place::of(&places, &asked.folder)?.read(&places, asked.changes)).await
}

/// So many names are looked up at once.
const NAMES_MOST: usize = 200;

/// The path of `name` from the top of the project on, when it is written from `folder` on,
/// which is below the top, or as a whole path in the project. Nothing for one that leads out.
fn placed(root: &Path, folder: &Path, name: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    let (above, name) = match Path::new(name).strip_prefix(root) {
        Ok(inside) => (Path::new(""), inside),
        Err(_) => (folder, Path::new(name)),
    };
    for part in above.components().chain(name.components()) {
        match part {
            Component::Normal(part) => parts.push(part.to_str()?),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub(super) async fn named(app: Arc<App>, asked: FindNamed) -> Result<FoundNamed> {
    if asked.names.len() > NAMES_MOST {
        return Err(invalid(format!(
            "at most {NAMES_MOST} names can be looked up at once"
        )));
    }
    let places = Arc::clone(&app.places);
    beside(move || {
        let Place { root, checkout } = Place::of(&places, &asked.folder)?;
        let browse = places.browse(&root)?;
        let folder = asked.folder.canonicalize().unwrap_or_default();
        let folder = folder.strip_prefix(&root).unwrap_or(Path::new(""));
        let mut found = Vec::new();
        let mut left = Vec::new();
        for name in asked.names.iter().map(String::as_str) {
            let there = [folder, Path::new("")].into_iter().find_map(|from| {
                let path = placed(&root, from, name)?;
                match browse.kind(&path)? {
                    EntryKind::File => Some(NamedThing::File { path }),
                    EntryKind::Folder => Some(NamedThing::Folder { path }),
                    _ => None,
                }
            });
            match there {
                Some(thing) => found.push(Named::new(name, thing)),
                None => left.push(name),
            }
        }
        // A word alone is the end of too many names.
        let ends = left.iter().copied().filter(|name| {
            let last = name.rsplit('/').next().unwrap_or_default();
            last.trim_start_matches('.').contains('.') && !name.starts_with(['/', '.', '~'])
        });
        let ends: Vec<&str> = ends.collect();
        for (name, path) in ends.iter().zip(browse.ending(&ends)) {
            if let Some(path) = path {
                found.push(Named::new(*name, NamedThing::File { path }));
            }
        }
        left.retain(|name| !found.iter().any(|one| one.name == *name));
        // The checkout can be a larger one, of which only the folder may be read.
        let Some(checkout) = checkout.filter(|checkout| checkout.root == root) else {
            return Ok(FoundNamed::new(root, found));
        };
        // A repository that git refuses still has its files.
        let commits = named::commits(&root, &left).unwrap_or_default();
        left.retain(|name| !commits.iter().any(|one| one.name == *name));
        found.extend(commits.into_iter().map(|it| {
            let changed = it.changed;
            let changed = changed.map(|it| NamedChange::new(it.files, it.added, it.removed));
            let commit = NamedCommit::new(it.id, it.title, it.author, it.at);
            Named::new(it.name, NamedThing::Commit(commit.with_changed(changed)))
        }));
        let branches = named::branches(&checkout, &left).unwrap_or_default();
        found.extend(branches.into_iter().map(|it| {
            let branch = NamedBranch::new(it.title, it.at).with_current(it.current);
            let branch = branch.with_local(it.local).with_pushed(it.pushed);
            Named::new(it.name, NamedThing::Branch(branch))
        }));
        Ok(FoundNamed::new(root, found))
    })
    .await
}

pub(super) async fn switch(app: Arc<App>, asked: SwitchBranch) -> Result<Branches> {
    let (places, folder) = (Arc::clone(&app.places), asked.folder.clone());
    let top = beside(move || {
        let place = Place::of(&places, &folder)?;
        let Some(checkout) = place.checkout else {
            let folder = place.root.display();
            return Err(invalid(format!("{folder} is not in a git repository")));
        };
        // The hooks and filters of the project run.
        if !places.is_trusted(&checkout.root) {
            return Err(untrusted(&checkout.root));
        }
        Ok(checkout.root)
    })
    .await?;
    refuse_worked_in(&app, top.clone()).await?;

    let places = Arc::clone(&app.places);
    beside(move || {
        if asked.new {
            git::create(&top, &asked.branch).map_err(from_git)?;
        } else {
            let checkout = Checkout::detect(&top);
            let is_on = checkout.is_some_and(|it| it.branch() == Some(&asked.branch));
            if !is_on && !git::has_branch(&top, &asked.branch).map_err(from_git)? {
                return Err(RpcError::of(
                    ErrorCode::NotFound,
                    format!("there is no branch {}", asked.branch),
                    "list the branches again",
                ));
            }
            git::switch(&top, &asked.branch).map_err(from_git)?;
        }
        Place::of(&places, &asked.folder)?.read(&places, true)
    })
    .await
}

/// Where the comparisons of each checkout keep what they need, until the app is gone.
#[derive(Default)]
pub(super) struct Comparing(Mutex<HashMap<PathBuf, TempDir>>);

impl Comparing {
    /// The folder for the checkout at `top`.
    fn dir(&self, top: &Path) -> Result<PathBuf> {
        let mut dirs = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(dir) = dirs.get(top) {
            return Ok(dir.path().to_owned());
        }
        let dir = tempfile::Builder::new().prefix("servo-changes-").tempdir();
        let dir = dir.map_err(|error| {
            let problem = format!("no folder could be made to compare the files in: {error}");
            RpcError::of(ErrorCode::Other, problem, "")
        })?;
        let path = dir.path().to_owned();
        dirs.insert(top.to_owned(), dir);
        Ok(path)
    }
}

/// The top of the checkout around `folder`, whose files the app may compare, and the folder
/// that this needs.
fn comparable(app: &App, folder: &Path) -> Result<(PathBuf, PathBuf)> {
    let Place { root, checkout } = Place::of(&app.places, folder)?;
    let Some(checkout) = checkout else {
        let folder = root.display();
        return Err(invalid(format!("{folder} is not in a git repository")));
    };
    if checkout.root != root {
        return Err(RpcError::of(
            ErrorCode::Denied,
            format!("{} is not open to the app", checkout.root.display()),
            "open the whole project",
        ));
    }
    if !app.places.is_trusted(&root) {
        return Err(untrusted(&root));
    }
    let dir = app.comparing.dir(&root)?;
    Ok((root, dir))
}

pub(super) async fn changes(app: Arc<App>, asked: ReadUncommitted) -> Result<ChangeSet> {
    beside(move || {
        let (top, dir) = comparable(&app, &asked.folder)?;
        uncommitted(&top, &dir).map_err(from_git)
    })
    .await
}

pub(super) async fn file_changes(app: Arc<App>, asked: ReadUncommittedFile) -> Result<FileDiff> {
    beside(move || {
        let (top, dir) = comparable(&app, &asked.folder)?;
        let around = asked.around.unwrap_or(AROUND);
        uncommitted_file(&top, &dir, &asked.file, around).map_err(from_git)
    })
    .await
}

pub(super) async fn file_content(app: Arc<App>, asked: ReadUncommittedContent) -> Result<BlobPart> {
    beside(move || {
        let (top, dir) = comparable(&app, &asked.folder)?;
        let bytes = uncommitted_content(&top, &dir, &asked.file, asked.side).map_err(from_git)?;
        Ok(blob_part(&bytes, asked.offset))
    })
    .await
}

/// Fail when a session is at work in the checkout at `root`, whose files would change under it.
async fn refuse_worked_in(app: &App, root: PathBuf) -> Result<()> {
    let (home, top) = (app.places.home().to_owned(), root.clone());
    let hosts = beside(move || {
        let found = HostFiles::new(&home).list();
        let mut hosts = found
            .map_err(|error| failure(&running::unread(&error)))?
            .hosts;
        hosts.retain(|host| Checkout::detect(&host.cwd).is_some_and(|it| it.root == top));
        Ok(hosts)
    })
    .await?;
    for host in hosts {
        // One that does not answer is taken at what it wrote down last.
        let was = matches!(host.state, HostState::Working | HostState::NeedsYou);
        if !is_at_work(app, &host.session).await.unwrap_or(was) {
            continue;
        }
        let name = host.title.map_or_else(
            || format!("session {}", host.session),
            |title| format!("“{title}”"),
        );
        return Err(RpcError::of(
            ErrorCode::Busy,
            format!("{name} is at work in {}", root.display()),
            "wait until it is done, or work in a new worktree",
        ));
    }
    Ok(())
}

pub(super) async fn relocate(app: Arc<App>, asked: MoveToWorktree) -> Result<MovedToWorktree> {
    let id = asked.id;
    app.stored(&id).await?;
    let from = app.library.cwd_of(&id).await.map_err(refusal)?;
    let from = from.ok_or_else(|| {
        invalid("the session has no log yet: start a new one in a worktree instead")
    })?;
    let (given, session, folder) = (app.projects.given().clone(), id.clone(), from.clone());
    let ground = beside(move || ground(&folder, &session, &given)).await?;
    refuse_busy(&app, &id).await?;

    let links = app.hold(&id);
    let moved = match stopping::stop(&id).await {
        Ok(()) => {
            let (home, session, from) = (app.home.clone(), id.clone(), from.clone());
            beside(move || carry_over(&home, &session, &from, &ground)).await
        }
        Err(fail) => Err(failure(&fail)),
    };
    let dir = match &moved {
        Ok((place, trusted)) => {
            let policy = match trusted {
                true => app.projects.policy_in(&from),
                false => ProjectConfigPolicy::IgnoreUntrusted,
            };
            app.projects.treat(&place.cwd, policy);
            &place.cwd
        }
        Err(_) => &from,
    };
    let stored = Asked::Stored {
        id: id.clone(),
        model: None,
    };
    let start = app.library.start_in(stored, Some(dir));
    app.go_on(links, id, start).await;
    moved.map(|(place, _)| place)
}

/// What making a worktree for the session `id` in `folder` takes, unless it gets none.
fn ground(folder: &Path, id: &SessionId, given: &Given) -> Result<Ground> {
    if folder.to_str().is_some_and(|folder| is_chat(folder, id)) {
        return Err(invalid("a chat cannot have a worktree"));
    }
    let failed = |refusal| failure(&refused(refusal));
    if let Some(why) = agent::no_worktree_for(folder).map_err(failed)? {
        return Err(invalid(format!("it cannot have a worktree: {why}")));
    }
    if Checkout::detect(folder).is_some_and(|checkout| checkout.is_linked()) {
        return Err(invalid("the session is in a worktree of its own already"));
    }
    let ground = Ground::for_fork(folder, given).map_err(|fail| failure(&fail))?;
    match ground.makes_worktrees() {
        true => Ok(ground),
        false => Err(invalid("the worktree plugin is off")),
    }
}

/// Make the worktree, and move the session there. Until it is moved a failure leaves nothing
/// behind. Answers whether the worktree has the trust that the folder has.
fn carry_over(
    home: &Path,
    id: &SessionId,
    from: &Path,
    ground: &Ground,
) -> Result<(MovedToWorktree, bool)> {
    let store = SessionStore::new(home);
    let tree = moving::held(&store, id).map_err(|fail| failure(&fail))?;
    // A session can go to a worktree more than once, and what is kept for it as a fork stays.
    let key = servo_agent_core::new_session_id();
    let made = ground.relocate(from, &key).map_err(|fail| failure(&fail))?;
    let (AgentWorktree { branch, .. }, filled) = &made;
    let (root, untrusted) = (&filled.path, &filled.untrusted);
    let cwd = below(from, root).unwrap_or_else(|| root.clone());
    let there = cwd.to_str().ok_or_else(|| {
        let problem = format!("the worktree {} is not a UTF-8 path", cwd.display());
        let hint = "set worktree.root to a path whose name is valid UTF-8";
        RpcError::of(ErrorCode::Other, problem, hint)
    });
    let said = there.and_then(|there| {
        let said = moving::move_held(&store, tree, there);
        said.map_err(|fail| failure(&fail))
    });
    let mut notes = match said {
        // The first says what the answer does.
        Ok(said) => said.into_iter().skip(1).collect(),
        // The log of the session itself is written last.
        Err(_) if store.cwd_of(id).is_some_and(|now| now == cwd) => Vec::new(),
        Err(error) => {
            ground.unfork(&made.0, &key);
            return Err(error);
        }
    };
    if let Some(why) = untrusted {
        notes.push(format!("Its worktree is not trusted: {why}."));
    }
    let problems = filled.included.problems.iter();
    notes.extend(problems.map(|problem| format!("{problem}.")));
    let place = MovedToWorktree::new(root.clone(), cwd, branch).with_notes(notes);
    Ok((place, untrusted.is_none()))
}
