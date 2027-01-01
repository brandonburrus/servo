//! What a mount has to name one by one, where macOS takes a pattern: the git directories and
//! project files below the workspace, Servo's lock files, and what the owner's file rules
//! guard.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{
    CONFIG_FILE, CURSOR_MCP_FILE, Denial, Error, ExecutorContext, FileAccess, FileRule, GIT_STEERS,
    LOCK_FILE, LOCK_SUFFIX, PROJECT_FILES, PathMatcher, PathPlaces, PermissionAccess,
    PermissionVerdict, Result, SERVO_HOME_DIR, SpawnSpec, TURN_LOCK_FILE, WORKTREE_MARK,
    follow_links, lock_beside,
};

use super::view::{Kind, View};
use crate::file_rules::checkout_of;
use crate::layout::{Layout, normalized, resolved_servo_home};

/// The folders looked through for git directories and project files, the nearest first.
const MOST_FOLDERS: usize = 5_000;

/// How long what was found below the workspace counts.
const STAYS: Duration = Duration::from_secs(10);

/// The files that the owner's rules can guard at once. Each is a mount, and bubblewrap takes
/// only so many arguments.
const MOST_GUARDED: usize = 1_000;

/// Holds what was fetched, not what somebody works on, and is most of a project's folders.
const FETCHED: &str = "node_modules";

/// What the kernel makes up, where a look takes seconds and finds nothing of anybody's.
const MADE_UP: [&str; 4] = ["/proc", "/sys", "/dev", "/run"];

/// What counts in the entry of a linked worktree besides [`GIT_STEERS`].
const WORKTREE_POINTERS: [&str; 2] = ["gitdir", LOCK];

/// Keeps git from removing a linked worktree.
const LOCK: &str = "locked";

/// How long ago a lock has to be made to be one that stays. Git and Servo have written why they
/// made theirs by then.
const LASTING: std::time::Duration = std::time::Duration::from_secs(2);

pub(super) struct Places {
    /// The folders of the project that commands write in: the workspace, or of a read-only one
    /// those that are left open.
    writes: Vec<PathBuf>,
    checkout: PathBuf,
    home: Option<PathBuf>,
    rules: Vec<FileRule>,
    /// Where Servo's lock files are, any of which ends in the same suffix.
    lock_folders: Vec<PathBuf>,
    /// The ones that are elsewhere.
    locks: Vec<PathBuf>,
    below: Mutex<Option<(Instant, Below)>>,
}

/// The files of a project that no command writes.
fn project_files() -> impl Iterator<Item = &'static str> {
    PROJECT_FILES.into_iter().chain([CURSOR_MCP_FILE])
}

/// What is below the folders that commands write in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Below {
    git: Vec<PathBuf>,
    project_files: Vec<PathBuf>,
}

impl Places {
    pub(super) fn new(context: &ExecutorContext, layout: &Layout) -> Result<Self> {
        let workspace = normalized(&context.workspace);
        let home = resolved_servo_home(context);
        // The names of the stored secrets stay in the default home when another is in use.
        let default_home = context.home.as_ref().map(|home| home.join(SERVO_HOME_DIR));
        let configs = home.as_ref().map(|home| home.join(CONFIG_FILE));
        let configs = configs.iter().chain(&context.user_config);
        let mut locks: Vec<PathBuf> = configs
            .map(|config| follow_links(&lock_beside(&follow_links(config).0)).0)
            .collect();
        if let Some(session) = &layout.own_session {
            locks.extend([LOCK_FILE, TURN_LOCK_FILE].map(|lock| session.join(lock)));
        }
        let mut rules = context.file_rules.clone();
        rules.retain(|rule| rule.verdict != PermissionVerdict::Allow);
        let places = Self {
            checkout: checkout_of(&workspace).unwrap_or_else(|| workspace.clone()),
            writes: match context.read_only {
                false => vec![workspace],
                true => layout.opened.clone(),
            },
            home: context.home.clone(),
            rules,
            lock_folders: home
                .iter()
                .chain(&default_home)
                .map(|folder| follow_links(folder).0)
                .collect(),
            locks,
            below: Mutex::default(),
        };
        // Here rather than at the first command, so that a rule nothing can hold stops the
        // session.
        places.guarded(&layout.writable, &places.checkout, &[])?;
        Ok(places)
    }

    /// Add these to the view of one command, and say which protected names nothing has yet.
    pub(super) fn add_to(
        &self,
        view: &mut View,
        layout: &Layout,
        spec: &SpawnSpec,
        granted: &[PathBuf],
    ) -> Result<Vec<PathBuf>> {
        for folder in &self.lock_folders {
            for name in names_in(folder) {
                if name.ends_with(LOCK_SUFFIX) {
                    view.set(&folder.join(name), Kind::Closed);
                }
            }
        }
        for lock in &self.locks {
            view.set(lock, Kind::Closed);
        }
        let mut missing = Vec::new();
        if !self.writes.is_empty() {
            let below = self.below();
            for git in &below.git {
                hold_git(view, git, &mut missing);
            }
            for file in &below.project_files {
                view.set(file, Kind::Fixed);
            }
            let denied = layout.write_denied.iter();
            missing.extend(denied.filter(|path| !path.exists()).cloned());
            for root in &self.writes {
                missing.extend(project_files().map(|name| root.join(name)));
            }
            missing.retain(|path| {
                path.symlink_metadata().is_err() && view.nearest(path) == Some(Kind::Open)
            });
            missing.sort();
            missing.dedup();
        }
        // Git and Servo take programs from these wherever a grant opens a folder.
        for folder in granted {
            let below = Below::of(folder);
            for git in &below.git {
                hold_git(view, git, &mut Vec::new());
            }
            for file in &below.project_files {
                view.set(file, Kind::Fixed);
            }
        }
        let FileAccess::Enforced { approved, .. } = &spec.files else {
            return Ok(missing);
        };
        let writable = [layout.writable.as_slice(), granted].concat();
        let mut checkouts = vec![self.checkout.clone()];
        checkouts.extend(checkout_of(&normalized(&spec.cwd)).filter(|root| *root != self.checkout));
        for checkout in checkouts {
            for (path, access) in self.guarded(&writable, &checkout, approved)? {
                let kind = match access {
                    PermissionAccess::Read => Kind::Closed,
                    _ => Kind::Fixed,
                };
                view.set(&path, kind);
                view.keep_above(&path);
            }
        }
        Ok(missing)
    }

    /// Whether the owner's rules would still refuse one of `denials` after a grant.
    pub(super) fn refuses(&self, layout: &Layout, granted: &[PathBuf], denials: &[Denial]) -> bool {
        let writable = [layout.writable.as_slice(), granted].concat();
        // Rules that cannot be read refuse everything.
        self.guarded(&writable, &self.checkout, &[])
            .map_or(true, |guarded| {
                guarded.iter().any(|(path, _)| {
                    denials
                        .iter()
                        .any(|denial| Path::new(&denial.target) == path)
                })
            })
    }

    /// The files that the owner's rules name, read against `checkout`, without the `approved`
    /// ones that a rule asks about.
    fn guarded(
        &self,
        writable: &[PathBuf],
        checkout: &Path,
        approved: &[FileRule],
    ) -> Result<Vec<(PathBuf, PermissionAccess)>> {
        let places = PathPlaces::new(checkout, self.home.as_deref(), writable);
        let mut found = Vec::new();
        for rule in &self.rules {
            let matcher = rule.pattern.resolve(&places)?;
            let mut let_past: Vec<PathMatcher> = Vec::new();
            for other in approved {
                if rule.verdict == PermissionVerdict::Ask && other.access == rule.access {
                    let_past.push(other.pattern.resolve(&places)?);
                }
            }
            for start in matcher.starts() {
                each_file(start, &mut |path| {
                    if matcher.is_match(path) && !let_past.iter().any(|past| past.is_match(path)) {
                        found.push((path.to_path_buf(), rule.access));
                    }
                    found.len() <= MOST_GUARDED
                });
            }
            if found.len() > MOST_GUARDED {
                return Err(Error::Invalid(format!(
                    "the linux sandbox cannot hold the file rule {:.100}: with the ones before \
                     it, it names more than {MOST_GUARDED} files. Name fewer, or close a whole \
                     folder with sandbox.read_deny",
                    rule.pattern.as_str()
                )));
            }
        }
        Ok(found)
    }

    fn below(&self) -> Below {
        let mut below = self.below.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((found, below)) = &*below
            && found.elapsed() < STAYS
        {
            return below.clone();
        }
        let found = Below::of_all(&self.writes);
        *below = Some((Instant::now(), found.clone()));
        found
    }
}

impl Below {
    fn of(folder: &Path) -> Self {
        Self::of_all(&[folder.to_path_buf()])
    }

    fn of_all(folders: &[PathBuf]) -> Self {
        let mut found = Self::default();
        let mut folders = VecDeque::from(folders.to_vec());
        let mut looked = 0;
        while let Some(folder) = folders.pop_front() {
            if MADE_UP.iter().any(|made_up| folder == Path::new(made_up)) {
                continue;
            }
            looked += 1;
            if looked > MOST_FOLDERS {
                break;
            }
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
                let path = entry.path();
                if name.to_string_lossy().ends_with(".git") {
                    found.git.push(path);
                } else if is_dir {
                    if name != FETCHED {
                        folders.push_back(path);
                    }
                } else if project_files().any(|file| path.ends_with(file)) {
                    found.project_files.push(path);
                }
            }
        }
        found
    }
}

/// Keep a git directory where it is, and what steers git in it as it is. The names of those
/// that are not there go to `missing`.
fn hold_git(view: &mut View, git: &Path, missing: &mut Vec<PathBuf>) {
    if !git.is_dir() {
        // A pointer to one.
        view.set(git, Kind::Fixed);
        return;
    }
    view.set(git, Kind::Open);
    for name in GIT_STEERS {
        view.set(&git.join(name), Kind::Fixed);
        // A folder that only ends like one has none of these, and needs none.
        if git.join("HEAD").exists() {
            missing.push(git.join(name));
        }
    }
    let worktrees = git.join("worktrees");
    view.set(&worktrees, Kind::Fixed);
    for name in names_in(&worktrees) {
        let entry = worktrees.join(name);
        // Its files come and go, and bubblewrap starts nothing once one is gone that it is to
        // mount. Without a place of its own it can only be read, like the folder above it.
        let Some(is_locked) = lasting_lock(&entry) else {
            continue;
        };
        // The same for a worktree whose files are not the command's to write, such as one of
        // an agent.
        let folder = worktree_of(&entry);
        if folder.is_none_or(|folder| view.nearest(&folder) != Some(Kind::Open)) {
            continue;
        }
        view.set(&entry, Kind::Open);
        for name in GIT_STEERS.into_iter().chain(WORKTREE_POINTERS) {
            // One made since is as likely to go away again.
            if name != LOCK || is_locked {
                view.set(&entry.join(name), Kind::Fixed);
            }
            missing.push(entry.join(name));
        }
    }
    // A submodule can have a path for a name, and submodules of its own.
    let mut folders = vec![git.join("modules")];
    while let Some(folder) = folders.pop() {
        for name in names_in(&folder) {
            let entry = folder.join(name);
            if entry.join("HEAD").is_file() {
                hold_git(view, &entry, missing);
            } else if entry.is_dir() {
                folders.push(entry);
            }
        }
    }
}

/// The folder of the linked worktree that `entry` is for.
fn worktree_of(entry: &Path) -> Option<PathBuf> {
    let pointer = std::fs::read_to_string(entry.join("gitdir")).ok()?;
    // Git can write it relative to the entry.
    let pointer = normalized(&entry.join(pointer.trim_end_matches('\n')));
    pointer.parent().map(Path::to_path_buf)
}

/// Whether the linked worktree of `entry` has a lock that stays, or `None` when git or Servo may
/// be making or removing the worktree.
fn lasting_lock(entry: &Path) -> Option<bool> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    // Git writes this one right after the lock.
    entry.join("gitdir").symlink_metadata().ok()?;
    let lock = entry.join(LOCK);
    let Ok(found) = lock.symlink_metadata() else {
        return Some(false);
    };
    let age = found.modified().ok().and_then(|made| made.elapsed().ok());
    if age.is_some_and(|age| age < LASTING) {
        return None;
    }
    // A command can have put anything there, and a pipe would never answer.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(lock);
    let mut said = Vec::new();
    let is_read = file.is_ok_and(|file| file.take(64).read_to_end(&mut said).is_ok());
    let is_mark = [b"initializing", WORKTREE_MARK.as_bytes()].contains(&said.trim_ascii());
    (!is_read || !is_mark).then_some(true)
}

/// Call `with` for `path`, or for each file below it, until it says to stop. Links are not
/// followed, and neither is what the kernel makes up.
fn each_file(path: &Path, with: &mut impl FnMut(&Path) -> bool) -> bool {
    let Ok(found) = path.symlink_metadata() else {
        return true;
    };
    if !found.is_dir() {
        return found.is_symlink() || with(path);
    }
    if MADE_UP.iter().any(|made_up| path == Path::new(made_up)) {
        return true;
    }
    let entries = std::fs::read_dir(path).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .all(|path| each_file(&path, with))
}

/// The names in `folder` that are text.
pub(super) fn names_in(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

#[cfg(test)]
mod tests;
