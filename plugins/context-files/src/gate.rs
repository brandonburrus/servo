//! Which files of a workspace may be shown to the model.
//!
//! A context file loads without trust in the project, so whatever leads to a file, its name, a
//! link, or an import, it must not reach what a stranger's repository could not say itself:
//! nothing outside the workspace, nothing that git ignores or keeps for itself, and nothing that
//! the owner closed to the model. Every file of the workspace that this plugin reads comes
//! through here, and is read at the place that was looked at.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use servo_agent_plugin_sdk::helpers::git::HostGit;
use servo_agent_plugin_sdk::helpers::program::{End, Limits};
use servo_agent_plugin_sdk::{ClosedFiles, open_unlinked};

/// Why a file is not shown, in the words that follow the name of the file.
pub(crate) type Reason = &'static str;

pub(crate) const OUTSIDE: Reason = "which is outside this project and was not read";
pub(crate) const NOT_TEXT: Reason = "which is not text and was not read";
const OF_GIT: Reason = "which belongs to git and was not read";
const IGNORED: Reason = "which git ignores and was not read";
const UNCHECKED: Reason = "which git could not check and was not read";
const HIDDEN: Reason = "which is hidden and was not read";
const CLOSED: Reason = "which the user closed to you and was not read";

/// Folders with the code of others, whose context files speak to those who work on that code.
const OF_OTHERS: [&str; 2] = ["node_modules", "site-packages"];
/// How often git is asked about one set of files. It fails for all of them when it refuses one,
/// so they are asked about in ever smaller groups.
const MOST_RUNS: usize = 24;
/// How long git may take over one group.
const TIME: Duration = Duration::from_secs(5);

/// A file of the workspace that may be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    /// As it was named, below the root, without `.` and `..`.
    pub(crate) path: PathBuf,
    /// With its links followed, which is where it is read.
    pub(crate) real: PathBuf,
}

/// Decides for one workspace.
pub(crate) struct Gate<'a> {
    pub(crate) root: &'a Path,
    /// With its links followed.
    pub(crate) real_root: PathBuf,
    closed: Option<&'a ClosedFiles>,
    in_git: bool,
}

impl<'a> Gate<'a> {
    pub(crate) fn new(root: &'a Path, closed: Option<&'a ClosedFiles>) -> Self {
        let real_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let in_git = real_root.ancestors().any(|it| it.join(".git").exists());
        Self {
            root,
            real_root,
            closed,
            in_git,
        }
    }

    /// Those of `paths` that may be shown, for files that load by the name they have.
    ///
    /// Such a file may be one that git ignores, as a `CLAUDE.local.md` is. Where a link leads is
    /// held to what an import is.
    pub(crate) fn own(&self, paths: Vec<PathBuf>) -> Vec<Target> {
        self.loaded(paths, false)
    }

    /// As [`own`](Self::own), for files in folders below the root. One in a folder that git
    /// ignores, or that holds the code of others, is not the project's.
    pub(crate) fn nested(&self, paths: Vec<PathBuf>) -> Vec<Target> {
        self.loaded(paths, true)
    }

    fn loaded(&self, paths: Vec<PathBuf>, is_nested: bool) -> Vec<Target> {
        let mut found: Vec<(Target, bool)> = paths
            .into_iter()
            .filter_map(|path| {
                let real = fs::canonicalize(&path).ok()?;
                let named = self.below(&path);
                let is_link = real != self.real_root.join(named);
                let of_others = |part: Component<'_>| {
                    OF_OTHERS.iter().any(|folder| part.as_os_str() == *folder)
                };
                if is_nested && named.components().any(of_others) {
                    return None;
                }
                self.check_place(&real).ok()?;
                if is_link {
                    self.check_link(&real).ok()?;
                }
                Some((Target { path, real }, is_link))
            })
            .collect();
        if self.in_git && (is_nested || found.iter().any(|(_, is_link)| *is_link)) {
            let mut asked: Vec<PathBuf> = vec![self.real_root.clone()];
            for (target, is_link) in &found {
                if *is_link {
                    asked.push(target.real.clone());
                }
                if is_nested {
                    let place = place_of(&target.path);
                    asked.extend(place.as_deref().and_then(Path::parent).map(Into::into));
                    asked.extend(place);
                }
            }
            let answers = ask_git(&self.real_root, asked);
            let is_ignored = |path: &Path| answers.get(path).copied().flatten();
            // All below a root that is itself ignored would be, and yet it is worked on.
            let is_root_ignored = is_ignored(&self.real_root) == Some(true);
            found.retain(|(target, is_link)| {
                if *is_link && is_ignored(&target.real) != Some(false) {
                    return false;
                }
                if !is_nested || is_root_ignored {
                    return true;
                }
                // A file that git tracks in such a folder is the project's.
                let place = place_of(&target.path);
                let mut both = place.iter().flat_map(|place| place.ancestors().take(2));
                !both.all(|it| is_ignored(it) == Some(true))
            });
        }
        found.into_iter().map(|(target, _)| target).collect()
    }

    /// Whether `path` may be shown to one who names it in a context file, but for what
    /// [`check_with_git`](Self::check_with_git) says.
    pub(crate) fn import(&self, path: PathBuf, real: PathBuf) -> Result<Target, Reason> {
        let Ok(below) = real.strip_prefix(&self.real_root) else {
            return Err(OUTSIDE);
        };
        let named = self.below(&path);
        if named.components().any(is_git) || self.is_of_git(&real) {
            return Err(OF_GIT);
        }
        if !self.in_git && below.components().chain(named.components()).any(is_hidden) {
            return Err(HIDDEN);
        }
        self.check_place(&real)?;
        Ok(Target { path, real })
    }

    /// Refuse those of `found` that git ignores, by the name they have or by where it leads.
    pub(crate) fn check_with_git(&self, found: &mut [(String, Result<Target, Reason>)]) {
        if !self.in_git || found.iter().all(|(_, target)| target.is_err()) {
            return;
        }
        let places = |target: &Target| {
            let mut places = vec![target.real.clone()];
            places.extend(place_of(&target.path).filter(|place| *place != target.real));
            places
        };
        let all = found.iter().filter_map(|(_, target)| target.as_ref().ok());
        let answers = ask_git(&self.real_root, all.flat_map(places).collect());
        for (_, target) in found {
            let Ok(file) = &target else {
                continue;
            };
            let mut mine = places(file)
                .into_iter()
                .map(|place| answers.get(&place).copied().flatten());
            if mine.clone().any(|answer| answer == Some(true)) {
                *target = Err(IGNORED);
            } else if mine.any(|answer| answer.is_none()) {
                *target = Err(UNCHECKED);
            }
        }
    }

    /// The file of `target`, by the way that was looked at: a link that is on it since is refused.
    pub(crate) fn open(&self, target: &Target) -> Option<File> {
        open_unlinked(
            &self.real_root,
            target.real.strip_prefix(&self.real_root).ok()?,
        )
        .ok()
    }

    /// `path` without the root it starts with.
    fn below<'b>(&self, path: &'b Path) -> &'b Path {
        path.strip_prefix(self.root)
            .or_else(|_| path.strip_prefix(&self.real_root))
            .unwrap_or(path)
    }

    /// What holds for every file, however it is reached.
    fn check_place(&self, real: &Path) -> Result<(), Reason> {
        if !real.starts_with(&self.real_root) {
            return Err(OUTSIDE);
        }
        if self.closed.is_some_and(|closed| closed.has(real)) {
            return Err(CLOSED);
        }
        real.is_file().then_some(()).ok_or(NOT_TEXT)
    }

    /// What holds for the end of a link, besides what git ignores.
    fn check_link(&self, real: &Path) -> Result<(), Reason> {
        if self.is_of_git(real) {
            return Err(OF_GIT);
        }
        // Tools keep their Markdown in hidden folders, and one of those may stand for another.
        let is_markdown = real
            .extension()
            .is_some_and(|ending| ending == "md" || ending == "mdc");
        let name = real.file_name().map(Path::new);
        let is_file_hidden = name.is_some_and(|name| name.components().any(is_hidden));
        let is_below_hidden = self.below(real).components().any(is_hidden);
        if !self.in_git && (is_file_hidden || is_below_hidden && !is_markdown) {
            return Err(HIDDEN);
        }
        Ok(())
    }

    /// Whether `real` is in a git directory by any name, such as that of a bare repository.
    fn is_of_git(&self, real: &Path) -> bool {
        self.below(real).components().any(is_git)
            || real
                .ancestors()
                .skip(1)
                .take_while(|folder| folder.starts_with(&self.real_root))
                .any(|folder| folder.join("HEAD").is_file() && folder.join("objects").is_dir())
    }
}

fn is_git(part: Component<'_>) -> bool {
    part.as_os_str().eq_ignore_ascii_case(".git")
}

fn is_hidden(part: Component<'_>) -> bool {
    part.as_os_str().as_encoded_bytes().starts_with(b".")
}

/// Where the entry `path` is. Git looks at nothing behind a link, so the folder has its links
/// followed, and the entry itself, which can be one, has not.
fn place_of(path: &Path) -> Option<PathBuf> {
    let folder = fs::canonicalize(path.parent()?).ok()?;
    Some(folder.join(path.file_name()?))
}

/// Whether git ignores each of `paths` in the repository around `root`, and `None` for one that
/// it cannot say it of.
fn ask_git(root: &Path, mut paths: Vec<PathBuf>) -> HashMap<PathBuf, Option<bool>> {
    paths.sort();
    paths.dedup();
    let mut answers = HashMap::new();
    let mut groups = VecDeque::from([paths]);
    let mut runs = 0;
    while let Some(mut group) = groups.pop_front() {
        let ignored = (runs < MOST_RUNS).then(|| ignored(root, &group)).flatten();
        runs += 1;
        match ignored {
            Some(ignored) => answers.extend(group.into_iter().map(|path| {
                let is_ignored = ignored.contains(&path);
                (path, Some(is_ignored))
            })),
            None if group.len() > 1 && runs < MOST_RUNS => {
                // One path that git refuses to look at, as in a submodule, fails them all.
                let rest = group.split_off(group.len() / 2);
                groups.extend([group, rest]);
            }
            None => answers.extend(group.into_iter().map(|path| (path, None))),
        }
    }
    answers
}

/// Which of `paths` git ignores in the repository around `root`. `None` when it cannot say.
fn ignored(root: &Path, paths: &[PathBuf]) -> Option<HashSet<PathBuf>> {
    let mut given = Vec::new();
    for path in paths {
        given.extend_from_slice(path.as_os_str().as_bytes());
        given.push(0);
    }
    let ran = HostGit::at(root)
        .run(["check-ignore", "-z", "--stdin"], &given, Limits::new(TIME))
        .ok()?;
    // It ends with 1 when it ignores none of them.
    if !matches!(ran.end, End::Exited(status) if matches!(status.code(), Some(0 | 1))) {
        return None;
    }
    let names = ran.stdout.split(|byte| *byte == 0);
    let names = names.filter(|name| !name.is_empty());
    Some(
        names
            .map(|name| PathBuf::from(OsStr::from_bytes(name)))
            .collect(),
    )
}

#[cfg(test)]
mod tests;
