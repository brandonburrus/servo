//! The worktrees in Servo's home, of which only those without work of their own go.

use std::fs;
use std::path::{Path, PathBuf};

use servo_agent_plugin_worktree::{assess, git};

/// How deep below its folder a worktree can be: in a folder of its repository, or in one
/// more when its name has a slash.
const DEPTH: usize = 4;

/// The worktrees in a folder.
#[derive(Debug, Default)]
pub(super) struct Worktrees {
    pub(super) goes: Vec<Worktree>,
    /// Each that stays, and why.
    pub(super) stays: Vec<(PathBuf, String)>,
}

/// One that git has everything of.
#[derive(Debug)]
pub(super) struct Worktree {
    pub(super) path: PathBuf,
    main: PathBuf,
    branch: Option<String>,
}

impl Worktrees {
    pub(super) fn read(folder: &Path) -> Self {
        let mut found = Self::default();
        let mut others = Vec::new();
        for path in checkouts(folder, DEPTH, &mut others) {
            match Worktree::read(&path) {
                Ok(worktree) => found.goes.push(worktree),
                Err(why) => found.stays.push((path, why)),
            }
        }
        let others = others.into_iter();
        found
            .stays
            .extend(others.map(|path| (path, "not made by Servo".to_owned())));
        found
    }
}

/// The checkouts below `dir`, with what is no checkout and no folder in `others`.
fn checkouts(dir: &Path, depth: usize, others: &mut Vec<PathBuf>) -> Vec<PathBuf> {
    let is_folder = fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir());
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    if !is_folder {
        return Vec::new();
    }
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    let mut found = Vec::new();
    for path in paths {
        let is_folder = fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir());
        if is_folder && path.join(".git").exists() {
            found.push(path);
        } else if is_folder && depth > 1 {
            found.extend(checkouts(&path, depth - 1, others));
        } else {
            others.push(path);
        }
    }
    found
}

impl Worktree {
    /// The worktree at `path`, or why it stays.
    fn read(path: &Path) -> Result<Self, String> {
        let refused =
            |refusal: git::Refusal| format!("git could not say what it holds: {}", refusal.problem);
        let path = fs::canonicalize(path).map_err(|error| error.to_string())?;
        let entries = git::list(&path).map_err(refused)?;
        let main = entries.iter().find(|entry| entry.main);
        let entry = entries
            .iter()
            .find(|entry| entry.path == path && !entry.main);
        let (Some(main), Some(entry)) = (main, entry) else {
            return Err("a repository of its own".to_owned());
        };
        if entry.locked.is_some() {
            return Err("locked with git worktree lock".to_owned());
        }
        let (removal, uncommitted) = assess("", entry, &main.path).map_err(refused)?;
        if removal.force || !uncommitted.is_empty() {
            return Err("changes that are not committed".to_owned());
        }
        if !removal.notes.is_empty() {
            return Err("commits that are nowhere else".to_owned());
        }
        Ok(Self {
            path,
            main: main.path.clone(),
            branch: entry.branch.clone(),
        })
    }

    /// Remove it, and its branch when Servo made that too. Git refuses if there is work in
    /// it by now.
    pub(super) fn remove(&self) -> Result<(), git::Refusal> {
        git::remove(&self.main, &self.path, false)?;
        if let Some(branch) = &self.branch
            && git::is_servo_branch(&self.main, branch).unwrap_or(false)
        {
            // One that git would lose commits with is kept, and is only a name.
            let _ = git::delete_branch(&self.main, branch);
        }
        Ok(())
    }
}

/// Remove `dir` and the folders below it that have nothing in them.
pub(super) fn remove_empty(dir: &Path) {
    let is_folder = fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir());
    if !is_folder {
        return;
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if !entry.path().join(".git").exists() {
            remove_empty(&entry.path());
        }
    }
    // Which refuses one that has something in it.
    let _ = fs::remove_dir(dir);
}
