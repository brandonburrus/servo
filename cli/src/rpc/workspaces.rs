//! The projects that an app groups sessions by, and which folders it may read.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use servo_agent_core::browse::Browse;
use servo_agent_core::{
    ProjectConfigPolicy, ProjectContent, ProjectRoot, SessionIndex, SessionStore, TrustStore,
    WorkspaceMark, WorkspaceMarks, WorkspacesError, load_sandbox_config, project_config_files,
    rfc3339_millis,
};
use servo_agent_plugin_worktree::git;
use servo_agent_sdk::protocol::rpc::{
    CreateWorkspace, EntryKind, FolderList, FolderRoot, ListFolders, ListWorkspaces, ListedFolder,
    OpenFolder, SetWorkspace, Workspace, Workspaces, WorkspacesChanged,
};
use servo_agent_sdk::{
    CURSOR_MCP_FILE, EmptyResult, Error, ErrorCode, PROJECT_MCP_FILE, RpcError, SessionMeta,
    Warning,
};

use super::{App, failure, refusal};
use crate::app;
use crate::manager::failed;
use crate::projects::Projects;
use crate::sessions;

/// How long between two looks at whether something was said about a project elsewhere.
const NEXT_LOOK: Duration = Duration::from_secs(1);

/// The most characters of a name, and of the name of an icon or a color.
const NAME_MOST: usize = 80;
const LOOK_MOST: usize = 40;

pub(super) type Result<T> = std::result::Result<T, RpcError>;

/// The projects of one home, and the folders in them that the app reads.
pub(super) struct Places {
    home: PathBuf,
    index: Arc<SessionIndex>,
    marks: WorkspaceMarks,
    projects: Projects,
    /// The folders that may be read, with what was read of them so far.
    open: Mutex<BTreeMap<PathBuf, Option<Read>>>,
    /// Whether the app hears of what changes.
    watched: AtomicBool,
}

/// A project that is about to be made.
pub(super) struct NewProject {
    pub(super) path: PathBuf,
    /// The same as text.
    pub(super) said: String,
    name: Option<String>,
    git: bool,
}

impl NewProject {
    /// Make its folder, with what `fill` puts in it. Nothing is left of it after a failure.
    pub(super) fn make(&self, fill: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        let said = &self.said;
        fs::create_dir(&self.path).map_err(|error| match error.kind() {
            std::io::ErrorKind::AlreadyExists => exists(said),
            _ => refusal(Error::Other(format!("{said} could not be made: {error}"))),
        })?;
        let filled = fill(&self.path).and_then(|()| match self.git {
            // One that came with the files stays as it is: it may be a link to another.
            true if fs::symlink_metadata(self.path.join(".git")).is_ok() => Ok(()),
            true => git::init(&self.path).map_err(|refused| {
                let hint = refused.hint.unwrap_or_default();
                RpcError::of(ErrorCode::Other, refused.problem, hint)
            }),
            false => Ok(()),
        });
        if filled.is_err() {
            self.unmake();
        }
        filled
    }

    /// Remove the folder, which only has what was put there just now.
    pub(super) fn unmake(&self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// A folder that is read, for as long as the config says the same of it.
struct Read {
    config: Vec<Stamp>,
    browse: Arc<Browse>,
}

/// When a file was last changed and how large it is, unless there is none.
type Stamp = Option<(SystemTime, u64)>;

impl Places {
    pub(super) fn new(home: PathBuf, index: Arc<SessionIndex>, projects: Projects) -> Self {
        Self {
            marks: WorkspaceMarks::new(&home),
            home,
            index,
            projects,
            open: Mutex::default(),
            watched: AtomicBool::new(false),
        }
    }

    pub(super) fn home(&self) -> &Path {
        &self.home
    }

    /// Each project that a session worked in or that the owner named, the one that was last
    /// worked in first, and whether it is hidden.
    fn all(&self) -> Result<Vec<(Workspace, bool)>> {
        let listed = SessionStore::new(&self.home).list_again(&self.index);
        let listed = listed.map_err(|error| refusal(failed(sessions::fail(error))))?;
        let mut marks = self.marks.read().unwrap_or_default();
        let trusted = TrustStore::at(self.home.join(servo_agent_core::TRUST_FILE)).grants();
        // A store that cannot be read trusts nothing.
        let trusted: BTreeSet<PathBuf> = trusted
            .into_iter()
            .flatten()
            .map(|(root, _)| root.as_path().to_path_buf())
            .collect();
        let mut roots = Roots::default();
        let mut found: BTreeMap<PathBuf, Times> = BTreeMap::new();
        for meta in listed
            .entries
            .iter()
            .filter(|meta| meta.parent_id.is_none() && !meta.chat)
        {
            let times = found.entry(roots.of(Path::new(&meta.cwd))).or_default();
            times.take(meta);
        }
        for (root, mark) in &marks {
            let times = found.entry(root.clone()).or_default();
            let made = mark.created_at.clone().unwrap_or_default();
            times.used = std::mem::take(&mut times.used).max(made);
        }
        let mut all: Vec<_> = found.into_iter().collect();
        all.sort_by(|(_, one), (_, other)| other.used.cmp(&one.used));
        let rows = all.into_iter().map(|(root, times)| {
            let mark = marks.remove(&root).unwrap_or_default();
            let hidden = times.hidden_by(&mark);
            let (is_trusted, missing) = (trusted.contains(&root), !root.is_dir());
            let name = mark.name.unwrap_or_else(|| folder_name(&root));
            let row = Workspace::new(root, name)
                .with_icon(mark.icon)
                .with_color(mark.color)
                .with_trusted(is_trusted)
                .with_missing(missing);
            (row, hidden)
        });
        Ok(rows.collect())
    }

    fn list(&self) -> Result<Workspaces> {
        let shown = self.all()?.into_iter().filter(|(_, hidden)| !hidden);
        let warnings = match self.marks.read() {
            Ok(_) => Vec::new(),
            Err(error) => vec![Warning::new(error.to_string(), error.hint())],
        };
        Ok(Workspaces::new(shown.map(|(row, _)| row).collect()).with_warnings(warnings))
    }

    fn set(&self, asked: SetWorkspace) -> Result<()> {
        let root = text(&asked.root)?;
        let name = asked.name.map(named).transpose()?;
        let icon = asked.icon.map(look).transpose()?;
        let color = asked.color.map(look).transpose()?;
        let is_known =
            self.is_open(&asked.root) || self.all()?.iter().any(|(row, _)| row.root == asked.root);
        if !is_known {
            return Err(RpcError::of(
                ErrorCode::NotFound,
                format!("{root} is no project of this owner"),
                "open it with folders.open, or start a session there",
            ));
        }
        let changed = self.marks.change(root, |mark| {
            for (said, kept) in [
                (name, &mut mark.name),
                (icon, &mut mark.icon),
                (color, &mut mark.color),
            ] {
                if let Some(said) = said {
                    *kept = Some(said).filter(|said| !said.is_empty());
                }
            }
            if let Some(hidden) = asked.hidden {
                mark.hidden_at = hidden.then(now);
            }
        });
        changed.map_err(|error| unsaid(&error))
    }

    /// Make a folder that nothing is in, and trust it.
    fn create(&self, asked: CreateWorkspace) -> Result<PathBuf> {
        let project = self.plan(&asked.path, asked.name, asked.git)?;
        project.make(|_| Ok(()))?;
        self.trust(&project)?;
        self.mark(&project)?;
        Ok(project.path)
    }

    /// The new project at `path`, once nothing speaks against it.
    pub(super) fn plan(&self, path: &Path, name: Option<String>, git: bool) -> Result<NewProject> {
        let name = name.map(named).transpose()?;
        let path = whole(path)?;
        let folder = path.file_name().zip(path.parent());
        let (folder, parent) = folder.ok_or_else(|| invalid("the disk itself is no project"))?;
        let parent = parent.canonicalize().map_err(|error| {
            let problem = format!("{} cannot be used: {error}", parent.display());
            RpcError::of(ErrorCode::NotFound, problem, "make that folder first")
        })?;
        let path = parent.join(folder);
        let said = text(&path)?.to_owned();
        if fs::symlink_metadata(&path).is_ok() {
            return Err(exists(&said));
        }
        // Opening the folder around it refuses the ones that are kept from being read.
        Browse::new(&parent, self.denied(None)?)?;
        let home = self
            .home
            .canonicalize()
            .unwrap_or_else(|_| self.home.clone());
        if parent.starts_with(home) {
            let problem = format!("{said} would be among the files of Servo itself");
            return Err(RpcError::of(
                ErrorCode::Denied,
                problem,
                "choose another folder",
            ));
        }
        // Trust is given to a repository as a whole, and nobody asked for that of this one.
        if !git && servo_agent_core::in_repository(&parent) {
            return Err(invalid(format!(
                "{} is in a git repository, so a project in it has to be one of its own",
                parent.display()
            )));
        }
        Ok(NewProject {
            path,
            said,
            name: name.filter(|name| !name.is_empty()),
            git,
        })
    }

    /// Trust `project`, unless something in it is what an owner is asked about.
    pub(super) fn trust(&self, project: &NewProject) -> Result<bool> {
        let made = ProjectContent::resolve(&project.path);
        let made = made.map_err(|error| refusal(Error::Other(error.to_string())))?;
        // Its servers are approved one by one, and yet a folder with one is asked about.
        let has_servers = [PROJECT_MCP_FILE, CURSOR_MCP_FILE]
            .iter()
            .any(|file| project.path.join(file).exists());
        if made.root().as_path() != project.path || !made.files().is_empty() || has_servers {
            return Ok(false);
        }
        let trust = TrustStore::at(self.home.join(servo_agent_core::TRUST_FILE));
        let granted = trust.grant(&made);
        granted.map_err(|error| refusal(Error::Other(error.to_string())))?;
        Ok(true)
    }

    /// Say what the owner calls `project`, and that it was made now.
    pub(super) fn mark(&self, project: &NewProject) -> Result<()> {
        let marked = self.marks.change(&project.said, |mark| {
            *mark = WorkspaceMark::default();
            mark.name.clone_from(&project.name);
            mark.created_at = Some(now());
        });
        marked.map(drop).map_err(|error| unsaid(&error))
    }

    /// The folders at `path`, or where to begin.
    fn folders(&self, path: Option<PathBuf>) -> Result<FolderList> {
        let listed = |path: PathBuf| {
            let repository = path.join(".git").exists();
            ListedFolder::new(path, repository)
        };
        let Some(path) = path else {
            let all = self.all()?.into_iter();
            let shown = all.filter(|(row, hidden)| !hidden && !row.missing);
            let sources = app::process_sources();
            let home = sources
                .ok()
                .and_then(|sources| app::user_home(&sources.env));
            let folders = shown.map(|(row, _)| row.root).chain(home);
            return Ok(FolderList::new(folders.map(listed).collect(), false));
        };
        let browse = Browse::new(&whole(&path)?, self.denied(None)?)?;
        let (entries, more) = browse.list("", None)?;
        let folders = entries
            .into_iter()
            .filter(|entry| !entry.denied && !entry.name.starts_with('.'))
            .filter(|entry| matches!(entry.kind, EntryKind::Folder | EntryKind::Link))
            .map(|entry| (entry.kind, browse.root().join(entry.name)))
            // A link to a folder is one that an owner can choose.
            .filter(|(kind, path)| *kind == EntryKind::Folder || path.is_dir());
        Ok(FolderList::new(
            folders.map(|(_, path)| listed(path)).collect(),
            more,
        ))
    }

    /// Let the folder at `path` be read from here on.
    fn open(&self, path: &Path) -> Result<PathBuf> {
        let browse = Browse::new(&whole(path)?, self.denied(None)?)?;
        let root = browse.root().to_path_buf();
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.entry(root.clone()).or_default();
        Ok(root)
    }

    /// Whether the owner chose `root` in this app, also when no session worked there yet.
    fn is_open(&self, root: &Path) -> bool {
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.contains_key(root)
    }

    /// The folder at `root`, if the app may read it.
    pub(super) fn browse(&self, root: &Path) -> Result<Arc<Browse>> {
        let config = self.stamps(root)?;
        let known = {
            let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
            open.get(root).map(|read| {
                let read = read.as_ref().filter(|read| read.config == config);
                read.map(|read| Arc::clone(&read.browse))
            })
        };
        match known {
            Some(Some(browse)) => return Ok(browse),
            Some(None) => {}
            None if self.is_of_a_project(root)? => {}
            None => {
                return Err(RpcError::of(
                    ErrorCode::Denied,
                    format!("{} is no project of this owner", root.display()),
                    "let the owner choose it, and open it with folders.open",
                ));
            }
        }
        let browse = Arc::new(Browse::new(root, self.denied(Some(root))?)?);
        // One that a link has taken the place of since.
        if browse.root() != root {
            return Err(invalid(format!("{} is a link", root.display())));
        }
        let read = Read {
            config,
            browse: Arc::clone(&browse),
        };
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.insert(root.to_path_buf(), Some(read));
        Ok(browse)
    }

    /// Whether the app may read `root`: a project, a worktree of one, or a folder it opened.
    pub(super) fn may_read(&self, root: &Path) -> Result<bool> {
        Ok(self.is_open(root) || self.is_of_a_project(root)?)
    }

    /// The folder that a session works in or would, for a file that its owner names. It opens
    /// nothing else to the app.
    pub(super) fn around(&self, folder: &Path) -> Result<Browse> {
        Ok(Browse::new(&whole(folder)?, self.denied(Some(folder))?)?)
    }

    /// Whether `root` is a project, or a worktree of one or of a folder that the app opened.
    /// The first session of such a folder can work in its worktree before it is listed.
    fn is_of_a_project(&self, root: &Path) -> Result<bool> {
        let all = self.all()?;
        let listed = |path: &Path| all.iter().any(|(row, _)| row.root == path);
        if listed(root) {
            return Ok(true);
        }
        let Ok(own) = ProjectRoot::resolve(root) else {
            return Ok(false);
        };
        if own.as_path() != root {
            return Ok(false);
        }
        let main = own.main_checkout();
        Ok(self.is_open(main.as_path()) || listed(main.as_path()))
    }

    /// What may not be read, by the owner's config and what the project in `folder` adds.
    fn denied(&self, folder: Option<&Path>) -> Result<Vec<PathBuf>> {
        let policy = match folder {
            Some(_) => ProjectConfigPolicy::SkipUntrusted,
            None => ProjectConfigPolicy::UserOnly,
        };
        let sources = app::sources_at(folder, policy, self.projects.given());
        let sources = sources.map_err(|fail| failure(&fail))?;
        let setup = load_sandbox_config(&sources).map_err(|error| failure(&error.into()))?;
        Ok(app::read_denied(
            &sources.env,
            Some(&self.home),
            sources.user_config.as_deref(),
            &setup.sandbox.read_deny,
        ))
    }

    /// The config files that say what may not be read in `folder`, as they are now.
    fn stamps(&self, folder: &Path) -> Result<Vec<Stamp>> {
        let sources = app::process_sources();
        let sources = sources.map_err(|error| refusal(Error::Other(error.to_string())))?;
        let files = sources.user_files().into_iter();
        let files = files.chain(project_config_files(folder));
        Ok(files.map(|file| stamp(&file)).collect())
    }
}

/// When the sessions of a project were started and used.
#[derive(Default)]
struct Times {
    started: String,
    used: String,
}

impl Times {
    fn take(&mut self, meta: &SessionMeta) {
        for (time, kept) in [
            (&meta.created_at, &mut self.started),
            (&meta.updated_at, &mut self.used),
        ] {
            if time > kept {
                kept.clone_from(time);
            }
        }
    }

    /// Whether `mark` hides the project, which no session was started in since.
    fn hidden_by(&self, mark: &WorkspaceMark) -> bool {
        let hidden = mark.hidden_at.as_ref();
        hidden.is_some_and(|hidden| self.started <= *hidden)
    }
}

/// The project of each folder, looked up once for all the sessions in it.
#[derive(Default)]
pub(super) struct Roots(HashMap<PathBuf, PathBuf>);

impl Roots {
    /// The main checkout of the repository that `folder` is in, or `folder` itself.
    pub(super) fn of(&mut self, folder: &Path) -> PathBuf {
        if let Some(root) = self.0.get(folder) {
            return root.clone();
        }
        let root = root_of(folder);
        self.0.insert(folder.to_path_buf(), root.clone());
        root
    }
}

fn root_of(folder: &Path) -> PathBuf {
    if let Ok(root) = ProjectRoot::resolve(folder) {
        return root.main_checkout().as_path().to_path_buf();
    }
    // A worktree that was removed is usually inside its repository, which is still there.
    let left = folder.ancestors().skip(1).find(|path| path.is_dir());
    let left = left.filter(|left| servo_agent_core::in_repository(left));
    match left.and_then(|left| ProjectRoot::resolve(left).ok()) {
        Some(root) => root.main_checkout().as_path().to_path_buf(),
        None => folder.to_path_buf(),
    }
}

/// The projects of `sessions` that the owner has hidden.
pub(super) fn hidden(
    home: &Path,
    sessions: &[SessionMeta],
    roots: &mut Roots,
) -> BTreeSet<PathBuf> {
    let mut marks = WorkspaceMarks::new(home).read().unwrap_or_default();
    marks.retain(|_, mark| mark.hidden_at.is_some());
    if marks.is_empty() {
        return BTreeSet::new();
    }
    let mut found: BTreeMap<PathBuf, Times> = BTreeMap::new();
    for meta in sessions {
        let times = found.entry(roots.of(Path::new(&meta.cwd))).or_default();
        times.take(meta);
    }
    let hidden = marks.into_iter().filter(|(root, mark)| {
        let times = found.get(root);
        times.is_none_or(|times| times.hidden_by(mark))
    });
    hidden.map(|(root, _)| root).collect()
}

pub(super) async fn list(app: Arc<App>, _: ListWorkspaces) -> Result<Workspaces> {
    let places = Arc::clone(&app.places);
    if !places.watched.swap(true, Ordering::Relaxed) {
        tokio::spawn(tell_changes(app));
    }
    beside(move || places.list()).await
}

/// Tell the app when another process or this one says something else about the projects.
async fn tell_changes(app: Arc<App>) {
    let files = [
        app.places.marks.path().to_path_buf(),
        app.home.join(servo_agent_core::TRUST_FILE),
    ];
    let look = || files.each_ref().map(|file| stamp(file));
    let mut before = look();
    loop {
        tokio::time::sleep(NEXT_LOOK).await;
        let after = look();
        if after != before {
            app.tell(&WorkspacesChanged::new());
            before = after;
        }
    }
}

pub(super) async fn set(app: Arc<App>, asked: SetWorkspace) -> Result<EmptyResult> {
    let places = Arc::clone(&app.places);
    beside(move || places.set(asked)).await?;
    Ok(EmptyResult::new())
}

pub(super) async fn create(app: Arc<App>, asked: CreateWorkspace) -> Result<FolderRoot> {
    let places = Arc::clone(&app.places);
    let made = beside(move || places.create(asked)).await?;
    Ok(FolderRoot::new(made))
}

pub(super) async fn folders(app: Arc<App>, asked: ListFolders) -> Result<FolderList> {
    let places = Arc::clone(&app.places);
    beside(move || places.folders(asked.path)).await
}

pub(super) async fn open(app: Arc<App>, asked: OpenFolder) -> Result<FolderRoot> {
    let places = Arc::clone(&app.places);
    let root = beside(move || places.open(&asked.path)).await?;
    Ok(FolderRoot::new(root))
}

/// Read files away from the threads that pass messages on.
pub(super) async fn beside<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|error| refusal(Error::Other(format!("it could not be read: {error}"))))?
}

fn stamp(file: &Path) -> Stamp {
    let found = fs::metadata(file).ok()?;
    Some((found.modified().ok()?, found.len()))
}

fn now() -> String {
    rfc3339_millis(SystemTime::now())
}

fn folder_name(root: &Path) -> String {
    let name = root.file_name().unwrap_or(root.as_os_str());
    name.to_string_lossy().into_owned()
}

fn invalid(problem: impl Into<String>) -> RpcError {
    refusal(Error::Invalid(problem.into()))
}

fn exists(path: &str) -> RpcError {
    let problem = format!("there is something at {path} already");
    RpcError::of(
        ErrorCode::Exists,
        problem,
        "choose another name, or open it",
    )
}

fn unsaid(error: &WorkspacesError) -> RpcError {
    RpcError::of(ErrorCode::Other, error.to_string(), error.hint())
}

fn text(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| invalid(format!("{} is not UTF-8", path.display())))
}

/// `path`, if it says where it is whatever folder one is in.
pub(super) fn whole(path: &Path) -> Result<PathBuf> {
    let up = path.components().any(|part| part == Component::ParentDir);
    if !path.is_absolute() || up {
        return Err(invalid(format!("{} is not a whole path", path.display())));
    }
    Ok(path.components().collect())
}

/// What the owner calls a project, on one line.
fn named(name: String) -> Result<String> {
    let name = name.trim();
    if name.chars().count() > NAME_MOST || name.chars().any(char::is_control) {
        return Err(invalid(format!(
            "a name is one line of at most {NAME_MOST} characters"
        )));
    }
    Ok(name.to_owned())
}

/// The name of an icon or a color, which only an app knows.
fn look(name: String) -> Result<String> {
    let fits = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    if name.len() > LOOK_MOST || !name.chars().all(fits) {
        return Err(invalid(format!(
            "the name of an icon or a color has at most {LOOK_MOST} letters, digits, dots, and dashes"
        )));
    }
    Ok(name)
}
