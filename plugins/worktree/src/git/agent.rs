//! The worktree an agent works in: what it starts from, what it leaves, and how it
//! goes.
//!
//! The model decides when these run, and it can write the project. So no git command
//! here runs a hook, and each one that could run a filter of the repository goes
//! through a [`Sandbox`]. Those are the commands that write the files of a working tree
//! and the ones that write an index: git reads a file again before it writes down that
//! the file is unchanged. The rest run out here, and take what they need from commits
//! and not from an index, which a command can replace at any moment.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use servo_agent_sdk::{AgentWorktree, PROJECT_FILE};

use super::{
    Checkout, HEAD_COMMIT, LIST, MAX_NAME, Refusal, With, checkout_of, drawn_name, head_commit,
    parse_entries, reason, run_git_with,
};

/// The first part of an agent's branch, and the folder its worktree is in.
pub const FOLDER: &str = "agents";

/// Where the commits agents started from are kept, one folder for each session.
const STARTS: &str = "refs/servo/agents";

/// What the first line of a branch's reflog says when Servo made the branch.
const MADE: &str = "servo: made for an agent";

/// What a worktree is locked with while its files are being written or removed. What
/// is missing from one is nobody's work.
const MARK: &str = "servo is making or removing this worktree";

/// What every git command run for an agent is told. Nothing here waits for a person,
/// and nothing goes on by itself afterwards.
const SETTINGS: [&str; 5] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "commit.gpgSign=false",
    "log.showSignature=false",
    "maintenance.auto=false",
];

/// Why a worktree is not removed, as the end of a sentence about it.
const UNCOMMITTED: &str = "holds changes that could not be committed";
const OFF_BRANCH: &str = "is no longer on its branch";
const UNFINISHED: &str = "is in the middle of a merge or a rebase";
const NESTED: &str = "holds a repository of its own, which no commit covers";
const IGNORED: &str = "holds a file that git ignores";
const STUCK: &str = "could not be removed";

/// Runs a `bash` command line where the session's own commands run, and gives what it
/// printed, whether it worked or not.
pub type Sandbox<'a> = &'a dyn Fn(&str) -> Result<String, String>;

/// `text` as one word of a shell command.
fn quoted(text: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"/._-+:@%,=".contains(&byte);
    if !text.is_empty() && text.bytes().all(plain) {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// A working tree, and what every git command run there starts with.
#[derive(Clone, Debug)]
struct Repo {
    dir: PathBuf,
    settings: Vec<String>,
}

impl Repo {
    fn at(dir: &Path) -> Result<Self, Refusal> {
        let mut settings = vec!["--no-pager".to_owned()];
        for setting in SETTINGS {
            settings.extend(["-c".to_owned(), setting.to_owned()]);
        }
        let mut repo = Self {
            dir: dir.to_path_buf(),
            settings,
        };
        // A hook can be named in the configuration too, where `core.hooksPath` does
        // not reach it. git fails when there is none.
        let named = repo
            .git(&[
                "config",
                "-z",
                "--name-only",
                "--get-regexp",
                r"^hook\..*\.command$",
            ])
            .unwrap_or_default();
        for hook in named
            .split('\0')
            .filter_map(|key| key.strip_suffix(".command"))
        {
            if hook.contains('=') {
                return Err(Refusal::hinted(
                    format!("the git hook {hook} cannot be turned off for an agent"),
                    "give it a name without = in it",
                ));
            }
            repo.settings
                .extend(["-c".to_owned(), format!("{hook}.enabled=false")]);
        }
        Ok(repo)
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>, Refusal> {
        let with = With {
            settings: &self.settings,
            stdout_limit: None,
        };
        run_git_with(&self.dir, args, with)?
            .map(|(output, _)| output)
            .map_err(Refusal::new)
    }

    fn git(&self, args: &[&str]) -> Result<String, Refusal> {
        self.run(args)
            .map(|output| String::from_utf8_lossy(&output).into_owned())
    }

    /// The command line of the same command, for a [`Sandbox`].
    fn line(&self, args: &[&str]) -> String {
        let dir = self.dir.to_string_lossy();
        ["git", "-C", &dir]
            .into_iter()
            .chain(self.settings.iter().map(String::as_str))
            .chain(args.iter().copied())
            .map(quoted)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Commit the files of the working tree on top of `parent`: staged, unstaged and
    /// untracked ones, without the ignored. `None` when they are the ones `parent` has.
    ///
    /// They go through the checkout's own index, or through one that starts as a copy
    /// of it: `index` is where it is and where the copy goes.
    fn commit(
        &self,
        index: Option<(&Path, &Path)>,
        parent: &str,
        message: &str,
        sandbox: Sandbox<'_>,
    ) -> Result<Option<String>, Refusal> {
        let write = format!(
            "{} && {}",
            self.line(&["add", "--all"]),
            self.line(&["write-tree"])
        );
        let line = match index {
            None => write,
            Some((own, copy)) => {
                let own = quoted(&own.to_string_lossy());
                let copy = quoted(&copy.to_string_lossy());
                // Its time is kept: git reads a file again that is newer than the index.
                format!(
                    "{{ [ ! -e {own} ] || cp -f -p {own} {copy}; }} && \
                     export GIT_INDEX_FILE={copy} && {write}"
                )
            }
        };
        let printed = sandbox(&line).map_err(|printed| Refusal::new(reason(&printed)))?;
        // Warnings come before it.
        let tree = printed.lines().last().unwrap_or_default().trim();
        if tree.is_empty() || !tree.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Refusal::new("git did not say what it wrote"));
        }
        if tree
            == self
                .git(&["rev-parse", &format!("{parent}^{{tree}}")])?
                .trim()
        {
            return Ok(None);
        }
        let mut author = self.clone();
        // A person who never told git their name can still run agents.
        if self.git(&["var", "GIT_COMMITTER_IDENT"]).is_err() {
            for setting in ["user.name=Servo", "user.email=servo@localhost"] {
                author
                    .settings
                    .extend(["-c".to_owned(), setting.to_owned()]);
            }
        }
        let commit = author.git(&["commit-tree", tree, "-p", parent, "-m", message])?;
        Ok(Some(commit.trim().to_owned()))
    }

    /// Make a branch for an agent called `label` at `start`, where neither the branch
    /// nor its place in `group` is taken.
    fn make_branch(
        &self,
        group: &Path,
        label: Option<&str>,
        start: &str,
    ) -> Result<String, Refusal> {
        let name = match label.map(slug).filter(|slug| !slug.is_empty()) {
            Some(slug) => slug,
            None => drawn_name("")?,
        };
        let mut number = 1;
        loop {
            let leaf = match number {
                1 => name.clone(),
                number => format!("{name}-{number}"),
            };
            let branch = format!("{FOLDER}/{leaf}");
            // A pattern also finds the branches below it, which git would not let this
            // one stand beside.
            let pattern = format!("refs/heads/{branch}");
            let taken = || -> Result<bool, Refusal> {
                Ok(group.join(&leaf).exists()
                    || !self
                        .git(&["for-each-ref", "--count=1", &pattern])?
                        .is_empty())
            };
            if !taken()? {
                match self.create_branch(&branch, start) {
                    Ok(()) => return Ok(branch),
                    // Another agent took the name in between.
                    Err(_) if taken()? => {}
                    Err(refusal) => return Err(refusal),
                }
            }
            number += 1;
        }
    }

    fn create_branch(&self, branch: &str, start: &str) -> Result<(), Refusal> {
        self.git(&[
            "update-ref",
            "--create-reflog",
            "-m",
            MADE,
            &format!("refs/heads/{branch}"),
            start,
            // It must not exist.
            "",
        ])
        .map(drop)
    }

    /// Delete `branch` if Servo made it and nobody has it checked out.
    fn drop_branch(&self, branch: &str) {
        let made = self
            .git(&[
                "log",
                "--walk-reflogs",
                "--format=%gs",
                &format!("refs/heads/{branch}"),
                "--",
            ])
            .is_ok_and(|log| log.lines().last() == Some(MADE));
        if made {
            // git refuses one that is checked out somewhere, and then it is in use.
            let _ = self.git(&["branch", "-D", "--quiet", "--", branch]);
        }
    }

    /// Write the files no command in the sandbox may write: every project file, and
    /// whatever is in a folder called like a git directory. They are written as git
    /// stores them, because a filter must not run out here.
    ///
    /// Links come last and nothing is replaced, so none is followed.
    fn write_protected(&self) -> Result<(), Refusal> {
        let listed = self.git(&["ls-tree", "-r", "-z", "HEAD"])?;
        let mut links = Vec::new();
        for (mode, id, name) in listed.split('\0').filter_map(committed) {
            let protected = name.rsplit('/').next() == Some(PROJECT_FILE)
                || name.split('/').any(|part| part.ends_with(".git"));
            if !protected {
                continue;
            }
            // git makes no such path, and refuses one a command put together by hand.
            let inside = name
                .split('/')
                .all(|part| !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".git"));
            if !inside {
                return Err(Refusal::new(format!(
                    "{name:?} is not a path in a worktree"
                )));
            }
            let path = self.dir.join(name);
            let failed = |error: std::io::Error| {
                Refusal::new(format!("could not write {}: {error}", path.display()))
            };
            if mode == "160000" {
                fs::create_dir_all(&path).map_err(failed)?;
                continue;
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(failed)?;
            }
            let contents = self.run(&["cat-file", "blob", id])?;
            if mode == "120000" {
                links.push((path, contents));
                continue;
            }
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            if mode == "100755" {
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o777);
            }
            options
                .open(&path)
                .and_then(|mut file| file.write_all(&contents))
                .map_err(failed)?;
        }
        for (path, target) in links {
            let target = String::from_utf8_lossy(&target).into_owned();
            #[cfg(unix)]
            let made = std::os::unix::fs::symlink(target, &path);
            #[cfg(not(unix))]
            let made = fs::write(&path, target);
            made.map_err(|error| {
                Refusal::new(format!("could not write {}: {error}", path.display()))
            })?;
        }
        Ok(())
    }
}

/// The mode, object and path of one entry of `git ls-tree -z`.
fn committed(entry: &str) -> Option<(&str, &str, &str)> {
    let (meta, name) = entry.split_once('\t')?;
    let mut fields = meta.split(' ');
    Some((fields.next()?, fields.nth(1)?, name))
}

/// `label` as the last part of a branch and a folder: lowercase letters, digits, `_`
/// and `-`. Empty when it has none of the first two.
fn slug(label: &str) -> String {
    let mut slug = String::new();
    for c in label.chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_start_matches(['-', '_']);
    // Room for the number a taken name gets.
    slug[..slug.len().min(MAX_NAME - 8)]
        .trim_end_matches(['-', '_'])
        .to_owned()
}

/// What `checkout` is in the middle of, when that leaves its files half done.
fn unfinished(checkout: &Checkout) -> Option<&'static str> {
    [
        ("MERGE_HEAD", "a merge"),
        ("rebase-merge", "a rebase"),
        ("rebase-apply", "a rebase"),
    ]
    .into_iter()
    .find(|(name, _)| checkout.git_dir.join(name).exists())
    .map(|(_, what)| what)
}

/// Whether the worktree at `path` was being filled or removed when that stopped.
fn is_marked(path: &Path) -> bool {
    Checkout::detect(path)
        .filter(|checkout| checkout.root == path)
        .and_then(|checkout| fs::read_to_string(checkout.git_dir.join("locked")).ok())
        .is_some_and(|locked| locked.trim() == MARK)
}

fn count(number: usize, one: &str) -> String {
    match number {
        1 => format!("1 {one}"),
        number => format!("{number} {one}s"),
    }
}

/// What an agent will start from, once there is room for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub worktree: AgentWorktree,
    /// How many untracked files are in it. `None` when nothing was uncommitted, so it
    /// starts at `HEAD`.
    pub untracked: Option<usize>,
}

/// Make the branch an agent of `session` called `label` will work on, at a commit that
/// has the files of `source`'s checkout as they are now. The worktree itself comes
/// later, below `root`.
///
/// `scratch` is an empty folder `sandbox` can write to, and `sandbox` can write to the
/// repository's objects.
///
/// # Errors
///
/// `source` is not in a git checkout, has no commit yet or is in the middle of a merge
/// or a rebase, or git refused. Nothing is left behind.
pub fn start(
    source: &Path,
    root: &Path,
    label: Option<&str>,
    session: &str,
    scratch: &Path,
    sandbox: Sandbox<'_>,
) -> Result<Start, Refusal> {
    let checkout = checkout_of(source)?;
    let repo = Repo::at(&checkout.root)?;
    let head = head_commit(&checkout, repo.git(HEAD_COMMIT))?;
    if let Some(what) = unfinished(&checkout) {
        return Err(Refusal::hinted(
            format!("{} is in the middle of {what}", checkout.root.display()),
            "finish or abort it first",
        ));
    }
    let top = checkout.root.to_str().ok_or_else(|| {
        Refusal::new(format!(
            "the checkout {} is not a UTF-8 path",
            checkout.root.display()
        ))
    })?;
    let group = root.join(checkout.repo_name()).join(FOLDER);
    if group.join(".git").exists() {
        return Err(Refusal::hinted(
            format!(
                "{} is a worktree, and those of agents go inside a folder of that name",
                group.display()
            ),
            "remove that worktree, or set worktree.root to another folder",
        ));
    }
    let untracked = repo
        .git(&["ls-files", "--others", "--exclude-standard", "-z"])?
        .split_terminator('\0')
        .count();
    // The copy is made in the sandbox too, because a command could have replaced the
    // index with a link to a file it may not read.
    let own = checkout.git_dir.join("index");
    let snapshot = repo
        .commit(
            Some((&own, &scratch.join("index"))),
            &head,
            "Uncommitted changes, copied for an agent",
            sandbox,
        )
        .map_err(|refusal| {
            Refusal::new(format!(
                "the uncommitted changes could not be copied: {refusal}"
            ))
        })?;
    let commit = snapshot.as_ref().unwrap_or(&head);
    let branch = repo.make_branch(&group, label, commit)?;
    let worktree = AgentWorktree::new(
        top,
        branch,
        commit.clone(),
        snapshot.is_some().then(|| head.clone()),
    );
    if snapshot.is_some() {
        // The branch may go before the session does, and then nothing else holds it.
        let kept = format!("{STARTS}/{session}/{}", start_name(&worktree));
        if let Err(refusal) = repo.git(&["update-ref", &kept, commit]) {
            repo.drop_branch(&worktree.branch);
            return Err(refusal);
        }
    }
    Ok(Start {
        worktree,
        untracked: snapshot.is_some().then_some(untracked),
    })
}

/// The end of the ref that keeps what `worktree` started from. A branch name is used
/// again once it is free, so the commit is part of it.
fn start_name(worktree: &AgentWorktree) -> String {
    let leaf = worktree.branch.rsplit('/').next().unwrap_or_default();
    format!("{leaf}/{}", worktree.start)
}

/// What an agent left behind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Left {
    /// Lines that hold only what Servo chose or counted itself.
    pub facts: Vec<String>,
    /// The files it changed, by names a command chose.
    pub files: Vec<String>,
}

/// An agent's worktree and branch, as its repository has them now.
#[derive(Debug)]
pub struct Tree<'a> {
    repo: Repo,
    held: &'a AgentWorktree,
    /// Where it goes when it has to be made.
    place: Option<PathBuf>,
    /// Where it is.
    path: Option<PathBuf>,
    /// Another worktree that has its branch checked out.
    elsewhere: Option<PathBuf>,
}

impl<'a> Tree<'a> {
    /// Look for `held` in its repository, below `root` when that is known. `None` when
    /// the checkout it was made from is gone.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn find(held: &'a AgentWorktree, root: Option<&Path>) -> Result<Option<Self>, Refusal> {
        let source = Path::new(&held.source);
        // Not one found further up, which would be some other repository.
        let Some(checkout) = Checkout::detect(source).filter(|checkout| checkout.root == source)
        else {
            return Ok(None);
        };
        let repo = Repo::at(source)?;
        let below = Path::new(&checkout.repo_name()).join(&held.branch);
        let place = root.map(|root| {
            let place = root.join(&below);
            // git lists a worktree by its real path.
            match (place.parent().map(fs::canonicalize), place.file_name()) {
                (Some(Ok(parent)), Some(leaf)) => parent.join(leaf),
                _ => place,
            }
        });
        let entries = parse_entries(&repo.git(LIST)?);
        let on_branch = |path: &Path, branch: Option<&str>| {
            path.exists() && branch == Some(held.branch.as_str())
        };
        // The place moves when `worktree.root` does, and the worktree does not.
        let path = entries
            .iter()
            .find(|entry| !entry.main && Some(&entry.path) == place.as_ref())
            .or_else(|| {
                entries.iter().find(|entry| {
                    !entry.main
                        && entry.path.ends_with(&below)
                        && on_branch(&entry.path, entry.branch.as_deref())
                })
            })
            .map(|entry| entry.path.clone())
            .filter(|path| path.exists());
        let elsewhere = entries
            .iter()
            .find(|entry| {
                Some(&entry.path) != path.as_ref()
                    && on_branch(&entry.path, entry.branch.as_deref())
            })
            .map(|entry| entry.path.clone());
        Ok(Some(Self {
            repo,
            held,
            place,
            path,
            elsewhere,
        }))
    }

    /// Where the worktree is, when it is there with all its files.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref().filter(|path| !is_marked(path))
    }

    /// Make the worktree on its branch, or on a new one where the agent started when
    /// the branch is gone. It has no files yet, and is marked until
    /// [`settle`](Self::settle).
    ///
    /// # Errors
    ///
    /// The branch is checked out somewhere else, or git refused.
    pub fn attach(&self) -> Result<PathBuf, Refusal> {
        if let Some(half) = &self.path {
            self.take_down(half)?;
        }
        let branch = &self.held.branch;
        if let Some(other) = &self.elsewhere {
            return Err(Refusal::blocked_worktree(
                format!("{branch} is checked out in {}", other.display()),
                "switch that checkout to another branch",
                other.clone(),
            ));
        }
        let place = self
            .place
            .as_ref()
            .ok_or_else(|| Refusal::new("there is no folder to make a worktree in"))?;
        if self.tip().is_none() {
            self.repo.create_branch(branch, &self.held.start)?;
        }
        let parent = place.parent().unwrap_or(place);
        fs::create_dir_all(parent).map_err(|error| {
            Refusal::new(format!("could not create {}: {error}", parent.display()))
        })?;
        self.repo.git(&[
            "worktree",
            "add",
            "--quiet",
            // A worktree somebody deleted by hand is still in git's list.
            "--force",
            "--no-checkout",
            "--lock",
            "--reason",
            MARK,
            "--",
            &place.to_string_lossy(),
            branch,
        ])?;
        Ok(fs::canonicalize(place).unwrap_or_else(|_| place.clone()))
    }

    /// Write the files of the worktree [`attach`](Self::attach) made at `path`, where
    /// `sandbox` can write.
    ///
    /// # Errors
    ///
    /// git or one of the repository's filters failed.
    pub fn fill(&self, path: &Path, sandbox: Sandbox<'_>) -> Result<(), Refusal> {
        let repo = Repo::at(path)?;
        repo.write_protected()?;
        // The refresh fails for every file that is not there yet. It is run for the
        // ones that are, which the reset then leaves alone.
        let line = format!(
            "{} && {{ {}; {}; }}",
            repo.line(&["read-tree", "HEAD"]),
            repo.line(&["update-index", "-q", "--refresh"]),
            repo.line(&["reset", "--quiet", "--hard", "--no-recurse-submodules"])
        );
        sandbox(&line).map(drop).map_err(|printed| {
            Refusal::new(format!(
                "the files of the worktree could not be written: {}",
                reason(&printed)
            ))
        })
    }

    /// Say that the worktree at `path` has all its files.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn settle(&self, path: &Path) -> Result<(), Refusal> {
        self.repo
            .git(&["worktree", "unlock", &path.to_string_lossy()])
            .map(drop)
    }

    /// Remove the worktree at `path`, whose work is committed or was never begun.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn take_down(&self, path: &Path) -> Result<(), Refusal> {
        let at = path.to_string_lossy();
        // A removal that is cut short must not look like files the agent deleted.
        if !is_marked(path) {
            self.repo
                .git(&["worktree", "lock", "--reason", MARK, &at])?;
        }
        // Forced, because the check git makes otherwise would run the repository's
        // filters out here. Twice, because it is locked.
        self.repo
            .git(&["worktree", "remove", "--force", "--force", "--", &at])
            .map(drop)
    }

    /// Commit what the agent left and say what it is. The worktree goes when `retire`
    /// says so or nothing was done in it, unless that would lose something; the branch
    /// goes when nothing was done, except that of an agent whose worktree could not be
    /// made, `unmade`: it holds what the agent was to start from. Doing this again
    /// changes nothing.
    ///
    /// # Errors
    ///
    /// git refused. What is there stays.
    pub fn end(&self, sandbox: Sandbox<'_>, retire: bool, unmade: bool) -> Result<Left, Refusal> {
        let mut path = self.path.as_deref();
        let mut kept = None;
        if let Some(at) = path {
            if is_marked(at) {
                self.take_down(at)?;
                path = None;
            } else {
                kept = self.commit_rest(at, sandbox);
            }
        }
        let tip = self.tip();
        let worked = tip.as_ref().filter(|tip| **tip != self.held.start);
        if let Some(at) = path {
            if kept.is_none() && has_ignored_file(at)? {
                kept = Some(IGNORED);
            }
            if kept.is_none() && (retire || worked.is_none()) && self.take_down(at).is_err() {
                kept = Some(STUCK);
            }
        }
        let mut left = Left::default();
        if let Some(tip) = worked {
            self.describe(tip, &mut left)?;
        } else if unmade {
            left.facts.push(format!(
                "Its worktree could not be made. Branch {} holds what it was to start from.",
                self.held.branch
            ));
        } else if kept.is_none() {
            self.repo.drop_branch(&self.held.branch);
        }
        if let (Some(at), Some(why)) = (path, kept) {
            left.facts.push(format!(
                "Its worktree stays at {}, because it {why}.",
                at.display()
            ));
        }
        Ok(left)
    }

    /// Take back what [`start`] made, for an agent that was not started after all.
    pub fn forget(&self) {
        self.repo.drop_branch(&self.held.branch);
        let pattern = format!("{STARTS}/*/{}", start_name(self.held));
        let kept = self
            .repo
            .git(&["for-each-ref", "--format=%(refname)", &pattern])
            .unwrap_or_default();
        for reference in kept.lines() {
            // One that stays holds a commit and nothing else.
            let _ = self.repo.git(&["update-ref", "-d", reference]);
        }
    }

    /// Which of `files`, by their paths in the source checkout, the worktree will not
    /// have because the commit it starts from does not.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn left_out<'f>(&self, files: &'f [String]) -> Result<Vec<&'f str>, Refusal> {
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let needed: Vec<(&str, Vec<String>)> = files
            .iter()
            .map(|file| (file.as_str(), committed_as(&self.repo.dir, file)))
            .collect();
        let mut args = vec!["ls-tree", "-z", "--name-only", &self.held.start, "--"];
        args.extend(
            needed
                .iter()
                .flat_map(|(_, paths)| paths.iter().map(String::as_str)),
        );
        let listed = self.repo.git(&args)?;
        let there: BTreeSet<&str> = listed.split('\0').collect();
        Ok(needed
            .iter()
            .filter(|(_, paths)| !paths.iter().all(|path| there.contains(path.as_str())))
            .map(|(file, _)| *file)
            .collect())
    }

    /// The commit the branch is at.
    fn tip(&self) -> Option<String> {
        let reference = format!("refs/heads/{}", self.held.branch);
        self.repo
            .git(&["rev-parse", "--verify", "--quiet", &reference])
            .ok()
            .map(|tip| tip.trim().to_owned())
    }

    /// Commit what is uncommitted at `path`, or say why it has to stay there.
    fn commit_rest(&self, path: &Path, sandbox: Sandbox<'_>) -> Option<&'static str> {
        let checkout = Checkout::detect(path).filter(|checkout| checkout.root == path);
        let Some(checkout) = checkout else {
            return Some(UNCOMMITTED);
        };
        if unfinished(&checkout).is_some() {
            return Some(UNFINISHED);
        }
        if checkout.branch() != Some(self.held.branch.as_str()) {
            return Some(OFF_BRANCH);
        }
        let commit = || -> Result<bool, Refusal> {
            let repo = Repo::at(path)?;
            let head = repo.git(HEAD_COMMIT)?.trim().to_owned();
            let message = format!("What {} left uncommitted", self.held.branch);
            let branch = format!("refs/heads/{}", self.held.branch);
            if let Some(commit) = repo.commit(None, &head, &message, sandbox)? {
                repo.git(&["update-ref", "-m", &message, &branch, &commit, &head])?;
            }
            // Of a repository inside this one, a commit holds only an id.
            let listed = repo.git(&["ls-tree", "-r", "-z", &branch])?;
            Ok(listed
                .split('\0')
                .filter_map(committed)
                .any(|(mode, _, name)| mode == "160000" && path.join(name).join(".git").exists()))
        };
        match commit() {
            Ok(false) => None,
            Ok(true) => Some(NESTED),
            Err(_) => Some(UNCOMMITTED),
        }
    }

    /// Say what is on the branch at `tip`, and how to take it.
    fn describe(&self, tip: &str, left: &mut Left) -> Result<(), Refusal> {
        let AgentWorktree {
            source,
            branch,
            start,
            base,
            ..
        } = self.held;
        let range = format!("{start}..{tip}");
        let number = |args: &[&str]| -> Result<usize, Refusal> {
            let counted = self.repo.git(args)?;
            counted
                .trim()
                .parse()
                .map_err(|_| Refusal::new(format!("git counted {counted:?} commits")))
        };
        let commits = number(&["rev-list", "--count", &range])?;
        left.files = self
            .repo
            .git(&["diff-tree", "-r", "-z", "--name-only", start, tip])?
            .split_terminator('\0')
            .map(str::to_owned)
            .collect();
        left.facts.push(format!(
            "Its work is on branch {branch}: {} and {}.",
            count(commits, "commit"),
            count(left.files.len(), "changed file"),
        ));
        if left.files.is_empty() {
            return Ok(());
        }
        // Picking commits needs them to follow the start one by one, which an agent
        // that merged or rewrote history does not leave.
        let picks = base.is_none()
            && self
                .repo
                .git(&["merge-base", "--is-ancestor", start, tip])
                .is_ok()
            && number(&["rev-list", "--count", "--merges", &range])? == 0;
        let short = self.repo.git(&["rev-parse", "--short", start])?;
        let short = short.trim();
        let take = if picks {
            format!("git cherry-pick {short}..{branch}")
        } else {
            let root = quoted(source);
            // Without the flag, the owner's `apply.whitespace` can change the work or
            // refuse it.
            format!(
                "git -C {root} diff-tree -p --binary {short} {branch} | git -C {root} apply \
                 --whitespace=nowarn"
            )
        };
        left.facts
            .push(format!("To take only its work, run: {take}"));
        Ok(())
    }
}

/// Whether the worktree at `path` has an ignored file in it that is not in a folder
/// ignored as a whole. git lists such a folder by its name, with a slash.
fn has_ignored_file(path: &Path) -> Result<bool, Refusal> {
    Ok(Repo::at(path)?
        .git(&[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ])?
        .split_terminator('\0')
        .any(|entry| !entry.ends_with('/')))
}

/// The paths below `root` that have to be committed for a checkout to have `file`: its
/// own, or the link it is reached through and what that leads to.
fn committed_as(root: &Path, file: &str) -> Vec<String> {
    let mut at = PathBuf::new();
    for part in Path::new(file) {
        at.push(part);
        if root.join(&at).is_symlink() {
            let target = fs::canonicalize(root.join(file)).ok();
            let inside = target
                .as_deref()
                .and_then(|target| target.strip_prefix(root).ok());
            return std::iter::once(at.as_path())
                .chain(inside)
                .map(|path| path.to_string_lossy().into_owned())
                .collect();
        }
    }
    vec![file.to_owned()]
}

#[cfg(test)]
mod tests;
