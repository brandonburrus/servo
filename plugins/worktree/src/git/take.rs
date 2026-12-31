//! Bringing what was done in the worktree of a fork into the checkout it was forked from.
//!
//! What is new in the fork is the difference between two commits: what it started from, or
//! what was last taken, and its files as they are now. It is applied to the files of the
//! source, never to its index, and all of it or none. git runs the filters of the
//! repository for that, and a command of either session can have written those, so it does
//! so in a [`Sandbox`]. The commits themselves are compared out here, where nothing of the
//! repository runs.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use servo_agent_sdk::changes::AROUND;
use servo_agent_sdk::changes::git::{self as compare, Problem};
use servo_agent_sdk::{CURSOR_MCP_FILE, ChangedFile, FileDiff, PROJECT_FILES};

use super::agent::{FORKS, Repo, Sandbox, Scratch, TAKEN, as_now, quoted, unfinished};
use super::{Checkout, HEAD_COMMIT, Refusal, checkout_of, reason};

const MESSAGE: &str = "The files of a fork, taken into the checkout it was made from";

/// How git compares two commits for a patch, whatever the owner's settings say. Every line
/// and mode is in it, and a file that has no lines is in it whole.
const PATCH: [&str; 11] = [
    "diff-tree",
    "-r",
    "-p",
    "--binary",
    "--full-index",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--no-renames",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// How it is applied, whatever the owner's settings say.
const APPLY: [&str; 7] = [
    "-c",
    "apply.ignoreWhitespace=no",
    "-c",
    "apply.whitespace=nowarn",
    "apply",
    "--binary",
    "-p1",
];

/// Which way changes go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Into,
    BackOut,
}

/// The changes between two commits, and the checkout they are for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changes {
    /// The checkout they go into, or come out of again.
    to: PathBuf,
    base: String,
    /// The commit that holds them.
    pub snapshot: String,
    /// The tree of that commit, which says whether they are still the same ones.
    pub tree: String,
    pub files: Vec<ChangedFile>,
    /// Those that changed and are not taken: a submodule, and a file that no command of a
    /// session may write.
    pub left_out: Vec<String>,
    /// Every name those have or had.
    skipped: Vec<String>,
    way: Way,
}

/// What a fork is compared with.
#[derive(Clone, Copy, Debug)]
pub struct Since<'a> {
    /// The commit the fork started at.
    pub start: &'a str,
    /// The commit that was taken last.
    pub taken: Option<&'a str>,
}

/// How `file` of [`Changes::files`] differs, read in the checkout at `fork`.
///
/// # Errors
///
/// The checkout is gone, or git no longer has what the file held.
pub fn hunks(fork: &Path, file: &ChangedFile) -> Result<FileDiff, Refusal> {
    let repo = Repo::at(&checkout_of(fork)?.root)?;
    compare::hunks(|args, stdin| repo.answer(args, stdin), file, AROUND).map_err(|problem| {
        match problem {
            Problem::Git(refusal) => refusal,
            _ => Refusal::new("git could not compare the file"),
        }
    })
}

impl Changes {
    /// What is new in the checkout at `fork` for the one that `source` is in. `files` can
    /// write to the objects of the repository.
    ///
    /// # Errors
    ///
    /// Either is in the middle of a merge or a rebase, the fork has commits of the source
    /// that it did not start with, or git refused.
    pub fn in_fork(
        fork: &Path,
        source: &Path,
        since: Since<'_>,
        scratch: Scratch<'_>,
        files: Sandbox<'_>,
    ) -> Result<Self, Refusal> {
        let (checkout, to) = (checkout_of(fork)?, checkout_of(source)?);
        if checkout.common_dir != to.common_dir {
            return Err(Refusal::new(format!(
                "{} is not a checkout of the same repository any more",
                to.root.display()
            )));
        }
        for checkout in [&checkout, &to] {
            settled(checkout)?;
        }
        let repo = Repo::at(&checkout.root)?;
        let head = repo.git(HEAD_COMMIT)?.trim().to_owned();
        let theirs = Repo::at(&to.root)?.git(HEAD_COMMIT)?.trim().to_owned();
        // It fails when they have nothing in common, and then nothing was merged.
        let shared = repo
            .git(&["merge-base", "--all", &head, &theirs])
            .unwrap_or_default();
        let ours = |commit: &str| {
            repo.git(&["merge-base", "--is-ancestor", commit, since.start])
                .is_ok()
        };
        if !shared.lines().all(ours) {
            return Err(Refusal::hinted(
                "the fork and its source were merged or rebased since the fork was made, so \
                 what is new in it cannot be told apart",
                match checkout.branch() {
                    Some(branch) => format!(
                        "commit in the fork, then run git merge {branch} in {}",
                        to.root.display()
                    ),
                    None => "bring its commits over with git".to_owned(),
                },
            ));
        }
        let snapshot = as_now(&repo, &checkout, &head, MESSAGE, scratch, files)?.unwrap_or(head);
        let base = since.taken.unwrap_or(since.start).to_owned();
        Self::between(&repo, to.root, base, snapshot, Way::Into)
    }

    /// What a take of `snapshot` brought into the checkout at `to`, for taking it back.
    ///
    /// # Errors
    ///
    /// The checkout is gone or is in the middle of a merge or a rebase, or git refused.
    pub fn of_take(
        to: &Path,
        start: &str,
        before: Option<&str>,
        snapshot: &str,
    ) -> Result<Self, Refusal> {
        let checkout = checkout_of(to)?;
        settled(&checkout)?;
        let repo = Repo::at(&checkout.root)?;
        let base = before.unwrap_or(start).to_owned();
        Self::between(
            &repo,
            checkout.root,
            base,
            snapshot.to_owned(),
            Way::BackOut,
        )
    }

    fn between(
        repo: &Repo,
        to: PathBuf,
        base: String,
        snapshot: String,
        way: Way,
    ) -> Result<Self, Refusal> {
        let printed = repo.git(&[
            "rev-parse",
            &format!("{base}^{{tree}}"),
            &format!("{snapshot}^{{tree}}"),
        ])?;
        let trees = printed
            .split_once('\n')
            .map(|(base, snapshot)| (base.trim().to_owned(), snapshot.trim().to_owned()))
            .ok_or_else(|| Refusal::new("git did not say what the commits hold"))?;
        let changed = compare::files(|args, stdin| repo.answer(args, stdin), &trees.0, &trees.1)
            .map_err(|problem| match problem {
                Problem::Git(refusal) => refusal,
                _ => Refusal::new("git could not compare the files"),
            })?;
        let modules = submodules(repo, &trees.0, &trees.1)?;
        let (left_out, files): (Vec<_>, Vec<_>) = changed
            .into_iter()
            .partition(|file| names(file).any(|name| modules.contains(name) || is_protected(name)));
        Ok(Self {
            to,
            base,
            snapshot,
            tree: trees.1,
            files,
            skipped: left_out.iter().flat_map(names).map(str::to_owned).collect(),
            left_out: left_out.into_iter().map(|file| file.path).collect(),
            way,
        })
    }

    /// The same changes the other way: out of the checkout again, or back into it.
    #[must_use]
    pub fn reversed(&self) -> Self {
        Self {
            way: match self.way {
                Way::Into => Way::BackOut,
                Way::BackOut => Way::Into,
            },
            ..self.clone()
        }
    }

    /// The checkout they are for.
    #[must_use]
    pub fn to(&self) -> &Path {
        &self.to
    }

    /// Every path that is written or removed.
    fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.iter().flat_map(names)
    }

    /// Write the patch to `scratch`, and give the arguments of git that use it.
    fn patch(&self, repo: &Repo, scratch: Scratch<'_>) -> Result<Vec<String>, Refusal> {
        let skipped: Vec<String> = self
            .skipped
            .iter()
            .map(|path| format!(":(top,literal,exclude){path}"))
            .collect();
        let range = [self.base.as_str(), &self.snapshot, "--"];
        let args: Vec<&str> = PATCH
            .into_iter()
            .chain(range)
            .chain(skipped.iter().map(String::as_str))
            .collect();
        let patch = repo.answer(&args, b"")?;
        let file = scratch.dir.join("taken.patch");
        fs::write(&file, patch).map_err(|error| {
            Refusal::new(format!("the changes could not be written down: {error}"))
        })?;
        let mut args: Vec<String> = APPLY.map(str::to_owned).to_vec();
        if self.way == Way::BackOut {
            args.push("--reverse".to_owned());
        }
        args.push(file.to_string_lossy().into_owned());
        Ok(args)
    }

    /// The files these changes do not fit, in the checkout as it is now. Nothing is written
    /// there. `files` is the sandbox of a session that works in that checkout.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn misfits(
        &self,
        scratch: Scratch<'_>,
        files: Sandbox<'_>,
    ) -> Result<Vec<String>, Refusal> {
        if self.files.is_empty() {
            return Ok(Vec::new());
        }
        let repo = Repo::at(&self.to)?;
        let args = self.patch(&repo, scratch)?;
        self.fit(&repo, &args, files)
    }

    fn fit(
        &self,
        repo: &Repo,
        args: &[String],
        files: Sandbox<'_>,
    ) -> Result<Vec<String>, Refusal> {
        let Err(printed) = files(&checking(repo, args)) else {
            return Ok(Vec::new());
        };
        let said: Vec<&str> = printed
            .lines()
            .filter_map(|line| line.strip_prefix("error: "))
            .collect();
        // `patch failed: <file>:<line>`, or `<file>: <why>`.
        let named = |path: &str| {
            said.iter().any(|said| {
                let rest = said.strip_prefix("patch failed: ").unwrap_or(said);
                rest.strip_prefix(path)
                    .is_some_and(|rest| rest.starts_with(':'))
            })
        };
        let misfits: BTreeSet<String> = self
            .paths()
            .filter(|path| named(path))
            .map(str::to_owned)
            .collect();
        match misfits.is_empty() {
            true => Err(Refusal::new(format!(
                "git could not say whether the changes fit: {}",
                reason(&printed)
            ))),
            false => Ok(misfits.into_iter().collect()),
        }
    }

    /// Write them to the files of the checkout, all of them or none. Gives back the files
    /// they do not fit, when there are any. `files` is the sandbox of a session that works
    /// in that checkout.
    ///
    /// # Errors
    ///
    /// They could not be written, and what was is put back. The refusal says so when that
    /// failed too.
    pub fn apply(&self, scratch: Scratch<'_>, files: Sandbox<'_>) -> Result<Vec<String>, Refusal> {
        if self.files.is_empty() {
            return Ok(Vec::new());
        }
        let repo = Repo::at(&self.to)?;
        let args = self.patch(&repo, scratch)?;
        let misfits = self.fit(&repo, &args, files)?;
        if !misfits.is_empty() {
            return Ok(misfits);
        }
        let failed = |why: &str| Refusal::new(format!("the changes could not be written: {why}"));
        let kept = self
            .keep(scratch, files)
            .map_err(|printed| failed(reason(&printed)))?;
        let all: Vec<&str> = args.iter().map(String::as_str).collect();
        // git passes over a file it finds outside the folder it runs in, and says nothing.
        // Applied, they fit the other way around.
        let mut back = args.clone();
        match self.way {
            Way::Into => back.insert(APPLY.len(), "--reverse".to_owned()),
            Way::BackOut => back.retain(|arg| arg != "--reverse"),
        }
        let line = format!("{} && {}", repo.line(&all), checking(&repo, &back));
        let Err(printed) = files(&line) else {
            return Ok(Vec::new());
        };
        let why = reason(&printed).to_owned();
        match files(&kept) {
            Ok(_) => Err(Refusal::new(format!(
                "the changes could not be written, and every file is as it was: {why}"
            ))),
            Err(printed) => Err(Refusal::hinted(
                format!(
                    "the changes could not be written: {why}. The files that were changed could \
                     not all be put back either: {}. They are: {}",
                    reason(&printed),
                    self.paths().collect::<Vec<_>>().join(", ")
                ),
                format!(
                    "compare them with what they were: git diff {} {}",
                    self.base, self.snapshot
                ),
            )),
        }
    }

    /// Copy the files that are about to be written, and give the line that puts them back.
    fn keep(&self, scratch: Scratch<'_>, files: Sandbox<'_>) -> Result<String, String> {
        let unwritable = |error: std::io::Error| error.to_string();
        let top = quoted(&self.to.to_string_lossy());
        let was = scratch.dir.join("was");
        fs::create_dir(&was).map_err(unwritable)?;
        let mut copy = vec![format!("cd {top}")];
        let mut back = vec![format!("cd {top}"), "failed=0".to_owned()];
        let paths: BTreeSet<&str> = self.paths().collect();
        // One `cp` copies as many files as it can: starting one for each is most of what a
        // take of many files takes.
        let mut folders: Vec<Together<'_>> = Vec::new();
        for path in paths {
            let here = quoted(&format!("./{path}"));
            back.push(format!("rm -f {here} || failed=1"));
            // A link is copied as one, and what it leads to is not read.
            if self.to.join(path).symlink_metadata().is_err() {
                continue;
            }
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            let number = folders
                .iter()
                .position(|together| together.takes(name))
                .unwrap_or_else(|| {
                    folders.push(Together::default());
                    folders.len() - 1
                });
            folders[number].add(name, here.clone());
            let there = quoted(&was.join(number.to_string()).join(name).to_string_lossy());
            let folder = quoted(&format!("./{folder}"));
            back.push(format!(
                "{{ mkdir -p {folder} && cp -pP {there} {here}; }} || failed=1"
            ));
        }
        for (number, together) in folders.iter().enumerate() {
            let to = was.join(number.to_string());
            fs::create_dir(&to).map_err(unwritable)?;
            let files = together.files.join(" ");
            let to = quoted(&to.to_string_lossy());
            copy.push(format!("cp -pP {files} {to}/ || exit 1"));
        }
        back.push("[ $failed = 0 ]".to_owned());
        // Written down, because the line could be longer than a command may be.
        let script = |name: &str, lines: &[String]| -> Result<String, String> {
            let file = scratch.dir.join(name);
            fs::write(&file, lines.join("\n") + "\n").map_err(unwritable)?;
            Ok(format!("sh {}", quoted(&file.to_string_lossy())))
        };
        let copy = script("copy.sh", &copy)?;
        let back = script("back.sh", &back)?;
        files(&copy)?;
        Ok(back)
    }

    /// Keep the commit these changes are in for as long as the fork `session` is stored, or
    /// let it go again once they were taken back. `refs` can write to the repository's
    /// refs.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn note(&self, session: &str, refs: Sandbox<'_>) -> Result<(), Refusal> {
        let repo = Repo::at(&self.to)?;
        let reference = format!("{FORKS}/{session}/{TAKEN}{}", self.snapshot);
        match self.way {
            Way::Into => repo.write(&["update-ref", &reference, &self.snapshot], refs),
            Way::BackOut => repo.write(&["update-ref", "-d", &reference], refs),
        }
    }
}

/// Files that one `cp` copies into one folder, so no two may have the same name.
#[derive(Default)]
struct Together<'a> {
    names: BTreeSet<std::borrow::Cow<'a, str>>,
    /// As words of a shell command.
    files: Vec<String>,
    bytes: usize,
}

impl<'a> Together<'a> {
    /// How long their words may be together, well below what a command may be anywhere.
    const MOST: usize = 64 * 1024;

    /// What a file system may take for the same name. Which others are the same depends on
    /// it, so two names that are not ASCII never go together.
    fn key(name: &str) -> std::borrow::Cow<'_, str> {
        match name.is_ascii() {
            true => name.to_ascii_lowercase().into(),
            false => "/".into(),
        }
    }

    fn takes(&self, name: &str) -> bool {
        self.bytes < Self::MOST && !self.names.contains(&Self::key(name))
    }

    fn add(&mut self, name: &'a str, word: String) {
        self.names.insert(Self::key(name));
        self.bytes += word.len();
        self.files.push(word);
    }
}

/// The line that says whether what `args` applies would fit.
fn checking(repo: &Repo, args: &[String]) -> String {
    let (settings, rest) = args.split_at(APPLY.len());
    let all: Vec<&str> = settings
        .iter()
        .map(String::as_str)
        .chain(["--check"])
        .chain(rest.iter().map(String::as_str))
        .collect();
    // What it says is read.
    format!("LC_ALL=C {}", repo.line(&all))
}

/// The name a file has, and the one it had.
fn names(file: &ChangedFile) -> impl Iterator<Item = &str> {
    std::iter::once(file.path.as_str()).chain(file.renamed_from.as_deref())
}

fn settled(checkout: &Checkout) -> Result<(), Refusal> {
    match unfinished(checkout) {
        None => Ok(()),
        Some(what) => Err(Refusal::hinted(
            format!("{} is in the middle of {what}", checkout.root.display()),
            "finish or abort it first",
        )),
    }
}

/// Whether no command of a session may write `path`, or it is beside a file of which that
/// is so and which has a folder of its own: a command may not make that folder either.
pub(super) fn is_protected(path: &str) -> bool {
    let is_beside = |file: &str| {
        let folder = Path::new(file).parent();
        let folder = folder.filter(|folder| !folder.as_os_str().is_empty());
        let beside = Path::new(path).ancestors().skip(1);
        folder.is_some_and(|folder| beside.into_iter().any(|dir| dir.ends_with(folder)))
    };
    let named = |file: &&str| Path::new(path).ends_with(file) || is_beside(file);
    PROJECT_FILES.iter().any(named)
        || Path::new(path).ends_with(CURSOR_MCP_FILE)
        || path.split('/').any(|part| part.ends_with(".git"))
}

/// The submodules that differ between two trees.
fn submodules(repo: &Repo, from: &str, to: &str) -> Result<BTreeSet<String>, Refusal> {
    let printed = repo.git(&["diff-tree", "-r", "-z", "--raw", "--no-renames", from, to])?;
    let mut fields = printed.split_terminator('\0');
    let mut found = BTreeSet::new();
    while let (Some(entry), Some(path)) = (fields.next(), fields.next()) {
        let mut modes = entry.trim_start_matches(':').split(' ').take(2);
        if modes.any(|mode| mode == "160000") {
            found.insert(path.to_owned());
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests;
