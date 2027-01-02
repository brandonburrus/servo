//! What changed in a checkout: since its last commit, since its branch left the default
//! one, and in an agent's worktree since the agent started.
//!
//! The files are taken into a private repository beside the session, and the comparison
//! is made there. The checkout's own git is asked what its commits and settings are, and
//! never for a file: its configuration can name programs that git runs on one, and a
//! command of the session can write that configuration. The owner's index is copied, so
//! git reads only the files that are not as the index has them, and it is never written.

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

use servo_agent_plugin_sdk::changes::git::{self as compare, Problem};
use servo_agent_plugin_sdk::{AgentWorktree, ChangeSide, ChangedFile, FileDiff, read_unlinked};

use super::agent::{Repo, STARTS, Tree};
use super::named::is_hash;
use servo_agent_plugin_sdk::helpers::git::HostGit;

use super::{Checkout, HEAD_COMMIT, Refusal, finished, private_dir, unwritable};

/// The private repository's folder in the plugin's own folder of the session.
const FOLDER: &str = "changes";

/// How much the private repository may hold before it starts over. It keeps what was
/// compared so that a file can still be read after it changed again.
const MOST_KEPT: u64 = 256 * 1024 * 1024;

/// The most that is read of the checkout's own ignore rules. The copy can be read by a
/// command that can put a link in their place, so no link is followed.
const MAX_EXCLUDE_BYTES: u64 = 1024 * 1024;

/// Outranks the attributes of the checkout. One could say of a file that it has no lines
/// to compare, and hide a change.
const ATTRIBUTES: &str = "* !diff\n";

/// What the private repository's git is told, whatever the checkout says.
const SETTINGS: [&str; 9] = [
    "core.bare=false",
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.untrackedCache=false",
    "core.splitIndex=false",
    "core.safecrlf=false",
    "core.useReplaceRefs=false",
    "gc.auto=0",
    "advice.addEmbeddedRepo=false",
];

/// The settings of the checkout that say how a file becomes what git keeps of it, and
/// that name no program.
const TAKEN: &str =
    r"^core\.(autocrlf|eol|filemode|symlinks|ignorecase|precomposeunicode|bigfilethreshold)$";

/// One comparison at a time, since they share an index.
static LOCK: Mutex<()> = Mutex::new(());

/// A checkout, and where its private repository is.
#[derive(Clone, Debug)]
pub(crate) struct Compared {
    checkout: Checkout,
    dir: PathBuf,
}

/// The files that differ from a commit, and what that commit is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Difference {
    pub(crate) files: Vec<ChangedFile>,
    pub(crate) from: From,
    /// The checkout that has them. `None` for an agent whose worktree is gone.
    pub(crate) root: Option<PathBuf>,
}

/// What the files are compared with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum From {
    /// Nothing: the repository has no commit.
    Nothing,
    /// The last commit, by the first line of its message.
    Commit(String),
    /// Where the branch left another one.
    Branch {
        branch: Option<String>,
        default: String,
    },
    /// What a commit was made on, which is named by its hash and the first line of its message.
    Parent { commit: String, subject: String },
    /// Where an agent started. `there` is whether its worktree still is.
    Agent { there: bool },
}

fn refused(problem: Problem<Refusal>) -> Refusal {
    match problem {
        Problem::Git(refusal) => refusal,
        Problem::Unreadable(what) => Refusal::new(what),
        _ => Refusal::new("git could not compare the files"),
    }
}

/// Remove what the comparisons of a session left in the plugin's folder `dir`.
pub(crate) fn forget(dir: &Path) {
    let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = fs::remove_dir_all(dir.join(FOLDER));
}

impl Compared {
    /// Compare in the checkout `cwd` is in, keeping what that needs below `dir`, the
    /// plugin's own folder of the session. `None` outside a checkout.
    pub(crate) fn at(cwd: &Path, dir: &Path) -> Option<Self> {
        Some(Self {
            checkout: Checkout::detect(cwd)?,
            dir: dir.join(FOLDER),
        })
    }

    /// The files that are not as the last commit has them.
    pub(crate) fn uncommitted(&self) -> Result<Difference, Refusal> {
        let own = Repo::at(&self.checkout.root)?;
        // Fails for one thing, a repository without a commit.
        let said = own.git(&[
            "log",
            "-1",
            "--no-show-signature",
            "--format=%H %s",
            "HEAD",
            "--",
        ]);
        let Some((head, subject)) = said
            .as_ref()
            .ok()
            .and_then(|said| said.trim_end().split_once(' '))
        else {
            return Ok(Difference {
                files: self.compare(&own, None, &self.checkout)?,
                from: From::Nothing,
                root: Some(self.checkout.root.clone()),
            });
        };
        Ok(Difference {
            files: self.compare(&own, Some(head), &self.checkout)?,
            from: From::Commit(subject.to_owned()),
            root: Some(self.checkout.root.clone()),
        })
    }

    /// The branch that this one is compared with. `None` when there is none, or when it
    /// is the one checked out.
    pub(crate) fn default_branch(&self) -> Result<Option<String>, Refusal> {
        let own = Repo::at(&self.checkout.root)?;
        if own.git(HEAD_COMMIT).is_err() {
            return Ok(None);
        }
        let remote = own.git(&[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ]);
        let there = |name: &str| {
            own.git(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{name}^{{commit}}"),
            ])
            .is_ok()
        };
        let default = remote
            .map(|name| name.trim().to_owned())
            .into_iter()
            .chain(["main".to_owned(), "master".to_owned()])
            .find(|name| match name.contains('/') {
                true => there(&format!("refs/remotes/{name}")),
                false => there(&format!("refs/heads/{name}")),
            });
        Ok(default.filter(|name| self.checkout.branch() != Some(name)))
    }

    /// The files that are not as they were where this branch left `default`.
    pub(crate) fn branch(&self, default: &str) -> Result<Difference, Refusal> {
        let own = Repo::at(&self.checkout.root)?;
        let full = match default.contains('/') {
            true => format!("refs/remotes/{default}"),
            false => format!("refs/heads/{default}"),
        };
        let left = own.git(&["merge-base", "HEAD", &full]).map_err(|_| {
            Refusal::new(format!(
                "this branch has no commit in common with {default}"
            ))
        })?;
        Ok(Difference {
            files: self.compare(&own, Some(left.trim()), &self.checkout)?,
            from: From::Branch {
                branch: self.checkout.branch().map(str::to_owned),
                default: default.to_owned(),
            },
            root: Some(self.checkout.root.clone()),
        })
    }

    /// The files that the commit `id` changed, compared with its first parent.
    pub(crate) fn commit(&self, id: &str) -> Result<Difference, Refusal> {
        let gone = || Refusal::new(format!("there is no commit {id} here"));
        // Anything else could name something that is no commit, or be an option of git's.
        if !is_hash(id) {
            return Err(gone());
        }
        let own = Repo::at(&self.checkout.root)?;
        let said = own.git(&[
            "log",
            "-1",
            "--no-show-signature",
            "--no-mailmap",
            "--format=%H%n%P%n%s",
            &format!("{id}^{{commit}}"),
            "--",
        ]);
        let said = said.map_err(|_| gone())?;
        let mut lines = said.lines();
        let mut next = || lines.next().unwrap_or_default();
        let (commit, parents, subject) = (next(), next(), next());
        // A branch can be called like one.
        if !commit.starts_with(id) {
            return Err(gone());
        }
        let to = commit_tree(&own, commit)?;
        let parent = parents
            .split(' ')
            .next()
            .filter(|parent| !parent.is_empty());
        let from = parent.map(|parent| commit_tree(&own, parent)).transpose()?;
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let private = self.private(&own, &self.checkout)?;
        let from = match from {
            Some(from) => from,
            None => private.text(&["hash-object", "-t", "tree", "-w", "--stdin"], b"")?,
        };
        let files = compare::files(|args, stdin| private.run(args, stdin), &from, &to);
        Ok(Difference {
            files: files.map_err(refused)?,
            from: From::Parent {
                commit: commit.to_owned(),
                subject: subject.to_owned(),
            },
            root: Some(self.checkout.root.clone()),
        })
    }

    /// The files that an agent on `branch` changed in the worktree it has of its own.
    /// `root` is where worktrees are made.
    pub(crate) fn agent(&self, branch: &str, root: Option<&Path>) -> Result<Difference, Refusal> {
        let own = Repo::at(&self.checkout.root)?;
        let gone = || Refusal::new("this agent's copy of the files is gone, and so is its branch");
        let leaf = branch.rsplit('/').next().unwrap_or_default();
        // No two agents of a repository ever have the same.
        let start = own.git(&[
            "for-each-ref",
            "--count=1",
            "--format=%(objectname)",
            &format!("{STARTS}/*/{leaf}"),
        ])?;
        let start = start.trim();
        if leaf.is_empty() || start.is_empty() {
            return Err(gone());
        }
        let source = self.checkout.root.to_string_lossy();
        let held = AgentWorktree::new(source, branch, start, None);
        let tree = Tree::find(&held, root)?.ok_or_else(gone)?;
        let there = tree.path().and_then(Checkout::at);
        let files = match &there {
            Some(copy) => self.compare(&own, Some(start), copy)?,
            None => {
                let tip = tree.tip().ok_or_else(gone)?;
                let (from, to) = (commit_tree(&own, start)?, commit_tree(&own, &tip)?);
                let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
                let private = self.private(&own, &self.checkout)?;
                compare::files(|args, stdin| private.run(args, stdin), &from, &to)
                    .map_err(refused)?
            }
        };
        Ok(Difference {
            files,
            from: From::Agent {
                there: there.is_some(),
            },
            root: there.map(|copy| copy.root),
        })
    }

    /// How one of the files that a comparison found differs.
    pub(crate) fn hunks(&self, file: &ChangedFile, around: u32) -> Result<FileDiff, Refusal> {
        let own = Repo::at(&self.checkout.root)?;
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let private = self.private(&own, &self.checkout)?;
        compare::hunks(|args, stdin| private.run(args, stdin), file, around).map_err(refused)
    }

    /// What one of the files that a comparison found held on `side`.
    pub(crate) fn content(&self, file: &ChangedFile, side: ChangeSide) -> Result<Vec<u8>, Refusal> {
        let own = Repo::at(&self.checkout.root)?;
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let private = self.private(&own, &self.checkout)?;
        compare::content(|args, stdin| private.run(args, stdin), file, side).map_err(refused)
    }

    /// The files of `copy` that are not as the commit `from` has them, or every file when
    /// there is no commit.
    fn compare(
        &self,
        own: &Repo,
        from: Option<&str>,
        copy: &Checkout,
    ) -> Result<Vec<ChangedFile>, Refusal> {
        let from = from.map(|from| commit_tree(own, from)).transpose()?;
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let private = self.private(own, copy)?;
        private.start_over_when_full()?;
        let from = match from {
            Some(from) => from,
            None => private.text(&["hash-object", "-t", "tree", "-w", "--stdin"], b"")?,
        };
        let now = private.capture(&from, copy)?;
        let mut files =
            compare::files(|args, stdin| private.run(args, stdin), &from, &now).map_err(refused)?;
        private.mark_filtered(&mut files, &filters(own)?)?;
        Ok(files)
    }

    /// The private repository, ready to read the files of `copy`.
    fn private(&self, own: &Repo, copy: &Checkout) -> Result<Private, Refusal> {
        let git_dir = self.dir.join("repo");
        if !git_dir.join("HEAD").is_file() {
            private_dir(&self.dir)?;
            let format = own
                .git(&["rev-parse", "--show-object-format"])
                .map_or_else(|_| "sha1".to_owned(), |format| format.trim().to_owned());
            let args = ["init", "--quiet", "--bare", "--template="].map(OsStr::new);
            let mut command = isolated(&self.dir, &[&args[..], &[git_dir.as_os_str()]].concat())?;
            // Objects are shared only between repositories of one format.
            command.env("GIT_DEFAULT_HASH", format);
            said(finished(&mut command, &["init"], None, b""))?;
        }
        let objects = self.checkout.common_dir.join("objects");
        let line = objects.to_string_lossy();
        if line.contains('\n') {
            return Err(Refusal::new(format!(
                "{line:?} has a line break in it, which git cannot share objects from"
            )));
        }
        private_dir(&git_dir.join("objects/info"))?;
        private_dir(&git_dir.join("info"))?;
        let exclude = read_unlinked(
            &self.checkout.common_dir,
            Path::new("info/exclude"),
            MAX_EXCLUDE_BYTES,
        )
        .unwrap_or_default();
        for (file, contents) in [
            ("objects/info/alternates", format!("{line}\n").as_bytes()),
            ("info/attributes", ATTRIBUTES.as_bytes()),
            ("info/exclude", &exclude),
        ] {
            let file = git_dir.join(file);
            fs::write(&file, contents).map_err(|error| unwritable(&file, &error))?;
        }
        let mut settings: Vec<OsString> = SETTINGS.map(OsString::from).to_vec();
        let taken = own.git(&["config", "-z", "--get-regexp", TAKEN]);
        for setting in taken.unwrap_or_default().split('\0') {
            // One without a value is on.
            if let Some((name, value)) = setting.split_once('\n') {
                settings.push(format!("{name}={value}").into());
            } else if !setting.is_empty() {
                settings.push(format!("{setting}=true").into());
            }
        }
        if let Ok(ignored) = own.git(&["config", "--path", "--get", "core.excludesFile"]) {
            let mut setting = OsString::from("core.excludesFile=");
            setting.push(self.checkout.root.join(ignored.trim_end_matches('\n')));
            settings.push(setting);
        }
        Ok(Private {
            git_dir,
            root: copy.root.clone(),
            settings,
        })
    }
}

/// The tree of a commit, as the checkout's own git knows it.
fn commit_tree(own: &Repo, commit: &str) -> Result<String, Refusal> {
    own.git(&["rev-parse", "--verify", &format!("{commit}^{{tree}}")])
        .map(|tree| tree.trim().to_owned())
}

/// The names of the filters the checkout has a program for. A file with another one is
/// kept as it is.
fn filters(own: &Repo) -> Result<HashSet<String>, Refusal> {
    // git fails when nothing matches, so this asks for one that always does too.
    let args = [
        "-c",
        "servo.asked=true",
        "config",
        "-z",
        "--name-only",
        "--get-regexp",
        r"^(filter\..*\.(clean|smudge|process)|servo\.asked)$",
    ];
    Ok(own
        .git(&args)?
        .split('\0')
        .filter_map(|key| key.strip_prefix("filter.")?.rsplit_once('.'))
        .map(|(name, _)| name.to_owned())
        .collect())
}

/// `git` with `args` for the folder `dir`, with nothing of the machine's configuration
/// or environment that would change what it does, and no network.
fn isolated(dir: &Path, args: &[&OsStr]) -> Result<Command, Refusal> {
    HostGit::at(dir)
        .alone()
        .command(args)
        .map_err(|missing| Refusal::hinted(missing.to_string(), missing.hint()))
}

fn said(finished: Result<Result<(Vec<u8>, bool), String>, Refusal>) -> Result<Vec<u8>, Refusal> {
    finished?.map(|(output, _)| output).map_err(Refusal::new)
}

/// The repository the comparisons are made in.
struct Private {
    git_dir: PathBuf,
    /// The checkout whose files are read.
    root: PathBuf,
    settings: Vec<OsString>,
}

impl Private {
    fn index(&self) -> PathBuf {
        self.git_dir.join("index")
    }

    fn run(&self, args: &[&str], stdin: &[u8]) -> Result<Vec<u8>, Refusal> {
        let mut all: Vec<&OsStr> = vec![
            OsStr::new("--no-pager"),
            OsStr::new("--git-dir"),
            self.git_dir.as_os_str(),
            OsStr::new("--work-tree"),
            self.root.as_os_str(),
        ];
        for setting in &self.settings {
            all.extend([OsStr::new("-c"), setting]);
        }
        all.extend(args.iter().map(OsStr::new));
        let mut command = isolated(&self.root, &all)?;
        command.env("GIT_INDEX_FILE", self.index());
        // The first arguments can be settings of the call's own.
        let verb = args
            .iter()
            .position(|arg| !arg.starts_with('-') && !arg.contains('='));
        said(finished(
            &mut command,
            &args[verb.unwrap_or_default()..],
            None,
            stdin,
        ))
    }

    fn text(&self, args: &[&str], stdin: &[u8]) -> Result<String, Refusal> {
        let printed = self.run(args, stdin)?;
        Ok(String::from_utf8_lossy(&printed).trim().to_owned())
    }

    /// The tree of every file of the checkout that is not ignored. `from` is what the
    /// files are compared with.
    fn capture(&self, from: &str, copy: &Checkout) -> Result<String, Refusal> {
        let index = self.index();
        let copied = copied(&copy.git_dir.join("index"), &index);
        // One that is split over several files cannot be read without the others.
        if !copied
            || self
                .run(&["ls-files", "--error-unmatch", "--", "."], b"")
                .is_err()
        {
            let _ = fs::remove_file(&index);
            self.run(&["read-tree", from], b"")?;
        }
        if let Err(refusal) = self.run(&["add", "--all", "--ignore-errors"], b"") {
            // A nested repository without a commit has nothing to compare, and everything
            // else was added.
            if !(refusal
                .problem
                .contains("does not have a commit checked out")
                || refusal.problem.contains("unable to index file"))
            {
                return Err(refusal);
            }
        }
        self.text(&["write-tree", "--missing-ok"], b"")
    }

    /// Mark the files that a filter in `known` stands before, and drop what was compared
    /// of them: one side is what the filter made and the other is what it was given.
    fn mark_filtered(
        &self,
        files: &mut [ChangedFile],
        known: &HashSet<String>,
    ) -> Result<(), Refusal> {
        if known.is_empty() || files.is_empty() {
            return Ok(());
        }
        let mut asked = Vec::new();
        for file in files.iter() {
            asked.extend_from_slice(file.path.as_bytes());
            asked.push(0);
        }
        let printed = self.run(&["check-attr", "-z", "--stdin", "filter"], &asked)?;
        let printed = String::from_utf8_lossy(&printed);
        // The path, `filter`, and its value, each ended by a NUL.
        let fields: Vec<&str> = printed.split('\0').collect();
        let filtered: BTreeMap<&str, &str> = fields
            .chunks_exact(3)
            .map(|field| (field[0], field[2]))
            .collect();
        for file in files {
            if filtered
                .get(file.path.as_str())
                .is_some_and(|name| known.contains(*name))
            {
                file.filtered = true;
                file.counts = None;
                // What git keeps of it before is not the file.
                file.sizes.0 = None;
            }
        }
        Ok(())
    }

    /// Drop every object when they take too much room. What an open screen still shows
    /// can then not be read any more, and taking the view again makes it.
    fn start_over_when_full(&self) -> Result<(), Refusal> {
        let objects = self.git_dir.join("objects");
        let listed = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten();
        let held: u64 = listed(&objects)
            .flat_map(|folder| listed(&folder.path()))
            .filter_map(|object| Some(object.metadata().ok()?.len()))
            .sum();
        if held <= MOST_KEPT {
            return Ok(());
        }
        for folder in listed(&objects).filter(|folder| folder.file_name() != "info") {
            fs::remove_dir_all(folder.path())
                .map_err(|error| unwritable(&folder.path(), &error))?;
        }
        Ok(())
    }
}

/// Copy the index at `own`, with its time: git reads a file again that is as new as the
/// index. Whether there was one to copy.
fn copied(own: &Path, to: &Path) -> bool {
    let copy = || -> std::io::Result<bool> {
        let meta = fs::symlink_metadata(own)?;
        if !meta.is_file() {
            return Ok(false);
        }
        let _ = fs::remove_file(to);
        fs::copy(own, to)?;
        let file = fs::File::options().write(true).open(to)?;
        file.set_modified(meta.modified()?)?;
        Ok(true)
    };
    copy().unwrap_or(false)
}

#[cfg(test)]
mod tests;
