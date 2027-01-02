//! The worktree an agent or a fork works in: what it starts from, what it leaves, and how
//! it goes.
//!
//! The model decides when these run, and it can write the project. So no git command
//! here runs a hook, and each one that could run a filter of the repository goes
//! through a [`Sandbox`]. Those are the commands that write the files of a working tree
//! and the ones that write an index: git reads a file again before it writes down that
//! the file is unchanged. The rest run out here, and take what they need from commits
//! and not from an index, which a command can replace at any moment.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::helpers::files::create_private;
use servo_agent_plugin_sdk::{AgentWorktree, WORKTREE_MARK};

use super::guard::OFFLINE;
use super::include::unchanged;
use super::take::is_protected;
use super::turns::Snapshot;
use super::{
    Checkout, HEAD_COMMIT, Head, LIST, MAX_NAME, RANDOM_NAME_TRIES, Refusal, With, branch_exists,
    checkout_of, drawn_name, head_commit, is_servo_branch, marker, no_link_on_the_way,
    parse_entries, program, read_small, reason, run_git_with,
};

/// The first part of an agent's branch, and the folder its worktree is in.
pub const FOLDER: &str = "agents";

/// Where the commits agents started from are kept, one folder for each session. Each
/// also reserves its agent's name: a stored session still goes by it after the branch is
/// gone, so another agent of that name would lose its worktree to the first one's end.
pub(super) const STARTS: &str = "refs/servo/agents";

/// Where the commit a fork started from is kept, one folder for each session. It can be the
/// only copy of what its source had not committed.
pub(super) const FORKS: &str = "refs/servo/forks";

/// Where those of one fork keep what was taken from it.
pub(super) const TAKEN: &str = "taken/";

/// What the first line of a branch's reflog says when Servo made the branch.
const MADE: &str = "servo: made for an agent";
const MADE_FOR_FORK: &str = "servo: made for a fork";

/// What every git command run for an agent is told. Nothing here waits for a person,
/// and nothing goes on by itself afterwards.
const SETTINGS: [&str; 6] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    NOT_REPLACED,
    "commit.gpgSign=false",
    "log.showSignature=false",
    "maintenance.auto=false",
];

/// Has git read the commit it is asked for. An agent can write a ref that puts another
/// one in its place.
const NOT_REPLACED: &str = "core.useReplaceRefs=false";

/// Why a worktree is not removed, as the end of a sentence about it.
const UNREADABLE: &str = "has files that git could not compare with its last commit";
const OFF_BRANCH: &str = "is no longer on its branch";
const UNFINISHED: &str = "is in the middle of a merge or a rebase";
const NESTED: &str = "holds a repository of its own, which no commit covers";
const IGNORED: &str = "holds a file that git ignores";
const STUCK: &str = "could not be removed";

/// Runs a `bash` command line where the session's own commands run, and gives what it
/// printed, whether it worked or not.
///
/// Every write below the `objects`, `refs` and `logs` of a repository goes through one.
/// The session's commands can write there, so they can put links there, and git out here
/// would follow one to whatever it names.
pub type Sandbox<'a> = &'a dyn Fn(&str) -> Result<String, String>;

/// Where the two kinds of work for an agent run.
#[derive(Clone, Copy)]
pub struct Sandboxes<'a> {
    /// Can write a working tree and the repository's objects, and runs its filters.
    pub files: Sandbox<'a>,
    /// Can write the repository's refs, and runs nothing the repository names.
    pub refs: Sandbox<'a>,
}

/// Where to work on a copy of a checkout's index, and what may not be read for it.
#[derive(Clone, Copy)]
pub struct Scratch<'a> {
    /// An empty folder that [`Sandboxes::files`] can write to.
    pub dir: &'a Path,
    /// The files git may not read in the checkout. One that did not change is taken
    /// as git has it, and one that did stops the start.
    pub unread: &'a dyn Fn(&Path) -> bool,
}

impl Scratch<'_> {
    /// Write a file `name` of this folder anew, and give its path. What a command left there
    /// by that name goes first, because a link would have this write somewhere else.
    pub(super) fn write(&self, name: &str, contents: impl AsRef<[u8]>) -> io::Result<PathBuf> {
        let path = self.dir.join(name);
        match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        create_private(&path)?.write_all(contents.as_ref())?;
        Ok(path)
    }
}

impl fmt::Debug for Scratch<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scratch")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Sandboxes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sandboxes").finish_non_exhaustive()
    }
}

/// What the script of [`Repo::commit`] prints when there is nothing to commit.
const SAME: &str = "unchanged";

/// `text` as one word of a shell command.
pub(super) fn quoted(text: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"/._-+:@%,=".contains(&byte);
    if !text.is_empty() && text.bytes().all(plain) {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// Whether git sees something else where a file is that commands may not read, as in the Linux
/// sandbox, and not the file itself with its time and size.
const HIDES_FILES: bool = cfg!(target_os = "linux");

/// A checkout's index, and where to work on a copy of it.
pub(super) struct Copied<'a> {
    pub(super) own: &'a Path,
    pub(super) copy: &'a Path,
    /// A file that lists the tracked files nobody may read, each ended by a NUL.
    pub(super) unread: Option<&'a Path>,
}

/// A working tree, and what every git command run there starts with.
#[derive(Clone, Debug)]
pub(super) struct Repo {
    dir: PathBuf,
    settings: Vec<String>,
    /// What the environment says of where objects are, when that is not the repository alone.
    objects: Vec<(&'static str, String)>,
}

impl Repo {
    pub(super) fn at(dir: &Path) -> Result<Self, Refusal> {
        let mut settings = vec!["--no-pager".to_owned()];
        for setting in SETTINGS {
            settings.extend(["-c".to_owned(), setting.to_owned()]);
        }
        let mut repo = Self {
            dir: dir.to_path_buf(),
            settings,
            objects: Vec::new(),
        };
        // A hook can be named in the configuration too, where `core.hooksPath` does
        // not reach it. git fails when nothing matches, so this asks for one that
        // always does too.
        let named = repo.git(&[
            "-c",
            "servo.asked=true",
            "config",
            "-z",
            "--name-only",
            "--get-regexp",
            r"^(hook\..*\..*|servo\.asked)$",
        ])?;
        let hooks: BTreeSet<&str> = named
            .split('\0')
            .filter_map(|key| key.rsplit_once('.'))
            .map(|(hook, _)| hook)
            .filter(|hook| hook.starts_with("hook."))
            .collect();
        for hook in hooks {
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

    /// The same, reading the objects in the folders `more` too, and writing them to `to`
    /// when that is given.
    ///
    /// # Errors
    ///
    /// A path is not UTF-8.
    pub(super) fn with_objects(
        mut self,
        to: Option<&Path>,
        more: &[&Path],
    ) -> Result<Self, Refusal> {
        let text = |path: &Path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or_else(|| Refusal::new(format!("{} is not a UTF-8 path", path.display())))
        };
        let mut read = more
            .iter()
            .map(|path| text(path))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(to) = to {
            let own = checkout_of(&self.dir)?.common_dir.join("objects");
            read.push(text(&own)?);
            self.objects.push(("GIT_OBJECT_DIRECTORY", text(to)?));
        }
        // Several are parted by a colon, and one with a colon in it is quoted as in C.
        let listed: Vec<String> = read
            .iter()
            .map(|path| match path.contains([':', '"', '\\', '\n']) {
                false => path.clone(),
                true => format!(
                    "\"{}\"",
                    path.replace('\\', "\\\\")
                        .replace('"', "\\\"")
                        .replace('\n', "\\n")
                ),
            })
            .collect();
        self.objects
            .push(("GIT_ALTERNATE_OBJECT_DIRECTORIES", listed.join(":")));
        Ok(self)
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>, Refusal> {
        self.answer(args, b"")
    }

    /// Run git with `stdin` to read, and give what it printed.
    pub(super) fn answer(&self, args: &[&str], stdin: &[u8]) -> Result<Vec<u8>, Refusal> {
        let env: Vec<(&str, &str)> = OFFLINE
            .into_iter()
            .chain(
                self.objects
                    .iter()
                    .map(|(name, value)| (*name, value.as_str())),
            )
            .collect();
        let with = With {
            limit: None,
            settings: &self.settings,
            env: &env,
            stdout_limit: None,
            stdin,
        };
        run_git_with(&self.dir, args, with)?
            .map(|(output, _)| output)
            .map_err(Refusal::new)
    }

    pub(super) fn git(&self, args: &[&str]) -> Result<String, Refusal> {
        self.run(args)
            .map(|output| String::from_utf8_lossy(&output).into_owned())
    }

    /// Run git where the session's commands run, for what it writes.
    pub(super) fn write(&self, args: &[&str], sandbox: Sandbox<'_>) -> Result<(), Refusal> {
        written(&self.line(args), sandbox)
    }

    /// The command line of the same command, for a [`Sandbox`].
    pub(super) fn line(&self, args: &[&str]) -> String {
        let dir = self.dir.to_string_lossy();
        let program = program(&self.dir);
        let objects: Vec<String> = match self.objects.as_slice() {
            [] => Vec::new(),
            objects => std::iter::once("env".to_owned())
                .chain(
                    objects
                        .iter()
                        .map(|(name, value)| format!("{name}={value}")),
                )
                .collect(),
        };
        objects
            .iter()
            .map(String::as_str)
            .chain([program.as_str(), "-C", &dir])
            .chain(self.settings.iter().map(String::as_str))
            .chain(args.iter().copied())
            .map(quoted)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Make a commit of the files of the working tree on top of `parent`: staged, unstaged
    /// and untracked ones, without the ignored. `None` when they are the ones `parent` has.
    /// No branch moves, and they go through a copy of the checkout's index, so the checkout
    /// stays as it is.
    pub(super) fn commit(
        &self,
        Copied { own, copy, unread }: Copied<'_>,
        parent: &str,
        message: &str,
        sandbox: Sandbox<'_>,
    ) -> Result<Option<String>, Refusal> {
        // Told to git here, because what names the owner may not reach the sandbox. A
        // person who never told git their name can still run agents.
        let (had, owner) = std::thread::scope(|both| {
            let owner = both.spawn(|| self.git(&["var", "GIT_COMMITTER_IDENT"]).ok());
            let had = self.git(&["rev-parse", &format!("{parent}^{{tree}}")]);
            (had, owner.join().ok().flatten())
        });
        let had = had?;
        let mut author = self.clone();
        let (name, email) = owner
            .as_deref()
            .and_then(|owner| owner.rsplit_once('>')?.0.split_once(" <"))
            .unwrap_or(("Servo", "servo@localhost"));
        for (key, value) in [("name", name), ("email", email)] {
            for who in ["user", "author", "committer"] {
                author
                    .settings
                    .extend(["-c".to_owned(), format!("{who}.{key}={value}")]);
            }
        }
        let write = format!(
            "{} && tree=$({}) && if [ \"$tree\" = {} ]; then echo {SAME}; else {} \"$tree\"; fi",
            self.line(&["add", "--all"]),
            self.line(&["write-tree"]),
            quoted(had.trim()),
            author.line(&["commit-tree", "-p", parent, "-m", message]),
        );
        let left = unread.map_or_else(String::new, |list| self.leave_unread(copy, list));
        let own = quoted(&own.to_string_lossy());
        let copy = quoted(&copy.to_string_lossy());
        // Its time is kept: git reads a file again that is newer than the index.
        let line = format!(
            "{{ [ ! -e {own} ] || cp -f -p {own} {copy}; }} && \
             export GIT_INDEX_FILE={copy} && {left}{write}"
        );
        let printed = sandbox(&line).map_err(|printed| Refusal::new(reason(&printed)))?;
        // Warnings come before it.
        let commit = printed.lines().last().unwrap_or_default().trim();
        if commit == SAME {
            return Ok(None);
        }
        if commit.is_empty() || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Refusal::new("git did not say what it wrote"));
        }
        Ok(Some(commit.to_owned()))
    }

    /// Refuse when one of the files that `unread` names has changes that git would record, or
    /// is new. By time and size alone, so that nothing reads them. `scratch` is a folder that
    /// `sandbox` can write to.
    fn refuse_changed(
        &self,
        own: &Path,
        scratch: &Path,
        unread: &dyn Fn(&str) -> bool,
        sandbox: Sandbox<'_>,
    ) -> Result<(), Refusal> {
        let mut changed = self.git(&["ls-files", "-z", "--others", "--exclude-standard"])?;
        if own.symlink_metadata().is_ok() {
            // Dated for the reason that `leave_unread` has. A file that is gone has nothing to read.
            let dated = scratch.join("looked-at");
            let copy = quoted(&dated.to_string_lossy());
            let own = quoted(&own.to_string_lossy());
            let line = format!("cp -f {own} {copy} && touch -t 203701010000 {copy}");
            sandbox(&line).map_err(|printed| Refusal::new(reason(&printed)))?;
            let mut looking = self.clone();
            looking
                .objects
                .push(("GIT_INDEX_FILE", dated.to_string_lossy().into_owned()));
            let ignored = "--ignore-submodules=all";
            changed += &looking.git(&[
                "diff-files",
                "-z",
                "--name-only",
                "--diff-filter=d",
                ignored,
            ])?;
        }
        match changed.split_terminator('\0').find(|file| unread(file)) {
            Some(file) => Err(Refusal::new(format!(
                "{file}: it has changes, and the agent may not read it"
            ))),
            None => Ok(()),
        }
    }

    /// Shell text to run before files are added to the index at `copy`, so that those
    /// `list` names stay as it has them and are not read. It fails when one changed.
    ///
    /// Git reads a file again that is as new as its index, to be sure of it. Against a
    /// copy dated far ahead it goes by time and size alone, and reads only a file
    /// those say has changed.
    fn leave_unread(&self, copy: &Path, list: &Path) -> String {
        let dated = quoted(&format!("{}.dated", copy.display()));
        let copy = quoted(&copy.to_string_lossy());
        let from = format!("--pathspec-from-file={}", list.display());
        let changed = self.line(&[
            "--literal-pathspecs",
            "add",
            "--all",
            &from,
            "--pathspec-file-nul",
        ]);
        let keep = self.line(&["update-index", "--skip-worktree", "-z", "--stdin"]);
        let list = quoted(&list.to_string_lossy());
        if HIDES_FILES {
            return format!("{keep} < {list} && ");
        }
        format!(
            "cp -f {copy} {dated} && touch -t 203701010000 {dated} && \
             GIT_INDEX_FILE={dated} {changed} && {keep} < {list} && "
        )
    }

    /// Make a branch for an agent of `session` called `label` at `start`, by a name no
    /// agent had before and whose place in `group` is free, and reserve that name.
    fn make_branch(
        &self,
        group: &Path,
        label: Option<&str>,
        start: &str,
        session: &str,
        sandbox: Sandbox<'_>,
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
            let had = format!("{STARTS}/*/{leaf}");
            let taken = || -> Result<bool, Refusal> {
                Ok(group.join(&leaf).exists()
                    || !self
                        .git(&["for-each-ref", "--count=1", &pattern, &had])?
                        .is_empty())
            };
            if !taken()? {
                // Both or neither. The branch may go before the session does, and then
                // nothing else holds the commit or the name.
                let made = written(
                    &format!(
                        "printf '%s\\n' {} {} | {}",
                        quoted(&format!("create {pattern} {start}")),
                        quoted(&format!("create {STARTS}/{session}/{leaf} {start}")),
                        self.line(&["update-ref", "--create-reflog", "-m", MADE, "--stdin"]),
                    ),
                    sandbox,
                );
                match made {
                    Ok(()) => return Ok(branch),
                    // Another agent took the name in between.
                    Err(_) if taken()? => {}
                    Err(refusal) => return Err(refusal),
                }
            }
            number += 1;
        }
    }

    /// Make a branch for the fork `session` at `start`, by a drawn name below `prefix` whose
    /// place in `group` is free, and keep what it started from.
    fn make_fork_branch(
        &self,
        group: &Path,
        prefix: &str,
        start: &str,
        session: &str,
        sandbox: Sandbox<'_>,
    ) -> Result<String, Refusal> {
        for _ in 0..RANDOM_NAME_TRIES {
            let branch = drawn_name(prefix)?;
            let reference = format!("refs/heads/{branch}");
            let taken = || -> Result<bool, Refusal> {
                Ok(group.join(&branch).exists()
                    || !self
                        .git(&["for-each-ref", "--count=1", &reference])?
                        .is_empty())
            };
            if taken()? {
                continue;
            }
            // Both or neither, since the owner can delete the branch.
            let made = written(
                &format!(
                    "printf '%s\\n' {} {} | {}",
                    quoted(&format!("create {reference} {start}")),
                    quoted(&format!("create {FORKS}/{session}/start {start}")),
                    self.line(&[
                        "update-ref",
                        "--create-reflog",
                        "-m",
                        MADE_FOR_FORK,
                        "--stdin"
                    ]),
                ),
                sandbox,
            );
            match made {
                // `/worktree rm` deletes a branch that has this. The sandbox lets no command
                // write the repository's config, and nothing of the project runs for it.
                Ok(()) => {
                    return self
                        .git(&["config", &marker(&branch), &branch])
                        .map(|_| branch);
                }
                // Something else took the name in between.
                Err(_) if taken()? => {}
                Err(refusal) => return Err(refusal),
            }
        }
        Err(Refusal::new("no free name for a worktree was found"))
    }

    /// Whether Servo made `branch` for an agent.
    fn made(&self, branch: &str) -> bool {
        let reference = format!("refs/heads/{branch}");
        self.git(&["log", "--walk-reflogs", "--format=%gs", &reference, "--"])
            .is_ok_and(|log| {
                log.lines()
                    .last()
                    .is_some_and(|first| [MADE, MADE_FOR_FORK].contains(&first))
            })
    }

    /// Delete `branch` if Servo made it and nobody has it checked out.
    fn drop_branch(&self, branch: &str, sandbox: Sandbox<'_>) {
        let reference = format!("refs/heads/{branch}");
        let made = self.made(branch);
        let in_use = self.git(LIST).map_or(true, |list| {
            parse_entries(&list)
                .iter()
                .any(|entry| entry.branch.as_deref() == Some(branch))
        });
        if made && !in_use {
            // One that stays is in nobody's way.
            let _ = self.write(&["update-ref", "--no-deref", "-d", &reference], sandbox);
        }
    }

    /// Write the files no command in the sandbox may write: every project file, and
    /// whatever is in a folder called like a git directory. They are written as git
    /// stores them, because a filter must not run out here.
    ///
    /// Links come last and nothing is replaced, so none is followed. Gives whether there
    /// were any.
    fn write_protected(&self) -> Result<bool, Refusal> {
        let listed = self.git(&["ls-tree", "-r", "-z", "HEAD"])?;
        let mut any = false;
        let mut links = Vec::new();
        for (mode, id, name) in listed.split('\0').filter_map(committed) {
            if !is_protected(name) {
                continue;
            }
            any = true;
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
        Ok(any)
    }
}

/// Run `line` where it can write what it writes and nothing a link there leads to.
fn written(line: &str, sandbox: Sandbox<'_>) -> Result<(), Refusal> {
    sandbox(line)
        .map(drop)
        .map_err(|printed| Refusal::new(reason(&printed)))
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

/// Why a fork of a session in `dir` cannot have a worktree, as the end of a sentence.
///
/// # Errors
///
/// git refused for another reason, which would keep it from making a worktree too.
pub fn no_worktree_for(dir: &Path) -> Result<Option<String>, Refusal> {
    // Not one found further up from a folder that is gone.
    if !dir.is_dir() {
        return Ok(Some(format!("{} is gone", dir.display())));
    }
    // A folder called `.git` that has no `HEAD` is no repository.
    let Some(checkout) = Checkout::detect(dir).filter(|checkout| checkout.head.is_some()) else {
        return Ok(Some(format!("{} is not in a Git checkout", dir.display())));
    };
    let root = checkout.root.display();
    if let Some(what) = unfinished(&checkout) {
        return Ok(Some(format!("{root} is in the middle of {what}")));
    }
    let head = Repo::at(&checkout.root)?.git(HEAD_COMMIT);
    match (head, &checkout.head) {
        (Err(_), Some(Head::Branch(_))) => Ok(Some(format!("{root} has no commit yet"))),
        (head, _) => head.map(|_| None),
    }
}

/// What `checkout` is in the middle of, when that leaves its files half done.
pub(super) fn unfinished(checkout: &Checkout) -> Option<&'static str> {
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
        .and_then(|checkout| read_small(&checkout.git_dir.join("locked")))
        .is_some_and(|locked| locked.trim() == WORKTREE_MARK)
}

fn count(number: usize, one: &str) -> String {
    match number {
        1 => format!("1 {one}"),
        number => format!("{number} {one}s"),
    }
}

/// A ref to what an agent of a deleted session started from, which is still there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// Its full name.
    pub reference: String,
    /// Whether nothing else leads to the commit. Otherwise git would not delete the ref.
    pub only_copy: bool,
}

impl Kept {
    /// The command that deletes it, for the owner to paste: a command the model ran can
    /// have chosen the name.
    #[must_use]
    pub fn deletion(&self) -> String {
        format!("git update-ref --no-deref -d {}", quoted(&self.reference))
    }
}

/// As many refs of one session as are gone through, since each takes a git command or two.
const MOST_KEPT: usize = 500;

/// Let go of what `sessions`, which are being deleted, and their agents started from in the
/// repository `source` is in, and say which refs are left. `refs` can write to the
/// repository's refs.
///
/// A commit that a branch, a tag or a remote's branch has is not lost with the ref, and
/// what was taken from a fork is in the files of its source. Any other holds changes the
/// owner had not committed, and may be the last copy of them.
///
/// A command the model ran can have written these refs. One that is a link to another ref
/// goes without what it leads to.
///
/// # Errors
///
/// git could not say what is there, or it is more than agents leave.
pub fn let_go(source: &Path, sessions: &[&str], refs: Sandbox<'_>) -> Result<Vec<Kept>, Refusal> {
    let repo = Repo::at(source)?;
    let mut kept = Vec::new();
    let folders = sessions
        .iter()
        .flat_map(|session| [STARTS, FORKS].map(|starts| format!("{starts}/{session}/")));
    for folder in folders {
        let held = repo.git(&[
            "for-each-ref",
            &format!("--count={}", MOST_KEPT + 1),
            "--format=%(objectname) %(refname) %(symref)",
            &folder,
        ])?;
        if held.lines().count() > MOST_KEPT {
            return Err(Refusal::new(format!(
                "more than {MOST_KEPT} refs are under {folder}"
            )));
        }
        for line in held.lines() {
            let mut fields = line.splitn(3, ' ');
            let (Some(commit), Some(reference), Some(link)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let was_taken = reference
                .strip_prefix(folder.as_str())
                .is_some_and(|name| name.starts_with(TAKEN));
            let elsewhere = repo.git(&[
                "for-each-ref",
                "--count=1",
                &format!("--contains={commit}"),
                "refs/heads",
                "refs/tags",
                "refs/remotes",
            ])?;
            let only_copy = !was_taken && link.is_empty() && elsewhere.is_empty();
            if only_copy
                || repo
                    .write(&["update-ref", "--no-deref", "-d", reference, commit], refs)
                    .is_err()
            {
                kept.push(Kept {
                    reference: reference.to_owned(),
                    only_copy,
                });
            }
        }
    }
    Ok(kept)
}

/// A ref to what an agent or a fork started from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    /// Its full name.
    pub reference: String,
    /// The commit it is at.
    pub commit: String,
    /// Whether no other ref leads to that commit, those of the same sessions aside.
    pub only_copy: bool,
}

/// The refs that Servo made for `sessions` in the repository `source` is in, those of
/// their agents and of the sessions themselves as forks.
///
/// # Errors
///
/// git could not say what is there, or it is more than agents leave.
pub fn held(source: &Path, sessions: &[&str]) -> Result<Vec<Held>, Refusal> {
    let repo = Repo::at(source)?;
    let folders: Vec<String> = sessions
        .iter()
        .flat_map(|session| [STARTS, FORKS].map(|refs| format!("{refs}/{session}/")))
        .collect();
    let mut args = vec!["for-each-ref", "--format=%(objectname) %(refname)"];
    let counted = format!("--count={}", MOST_KEPT + 1);
    args.push(&counted);
    args.extend(folders.iter().map(String::as_str));
    let listed = repo.git(&args)?;
    if listed.lines().count() > MOST_KEPT {
        return Err(Refusal::new(format!(
            "more than {MOST_KEPT} refs are kept for the session"
        )));
    }
    let own = |name: &str| {
        folders
            .iter()
            .any(|folder| name.starts_with(folder.as_str()))
    };
    let mut held = Vec::new();
    for line in listed.lines() {
        let Some((commit, reference)) = line.split_once(' ') else {
            continue;
        };
        let leading = repo.git(&[
            "for-each-ref",
            "--format=%(refname)",
            &format!("--contains={commit}"),
        ])?;
        held.push(Held {
            reference: reference.to_owned(),
            commit: commit.to_owned(),
            only_copy: leading.lines().all(own),
        });
    }
    Ok(held)
}

/// Delete `reference` in the repository `source` is in. One that is gone, or that is not
/// at `commit` any more, is left alone. `refs` can write to the repository's refs.
///
/// # Errors
///
/// git refused.
pub fn let_go_of(
    source: &Path,
    reference: &str,
    commit: &str,
    refs: Sandbox<'_>,
) -> Result<(), Refusal> {
    let repo = Repo::at(source)?;
    let at = repo.git(&["for-each-ref", "--format=%(objectname)", reference])?;
    if at.trim() != commit {
        return Ok(());
    }
    repo.write(&["update-ref", "--no-deref", "-d", reference, commit], refs)
}

/// What there is of an agent's branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Branch {
    /// It is gone, or it is not Servo's.
    None,
    /// Something is on it that the main checkout does not have.
    Unmerged,
    /// Nothing is lost with it.
    Merged,
}

/// What there is of the agent's branch `branch` in the repository whose main checkout is
/// `main`.
///
/// # Errors
///
/// git refused.
pub fn branch(main: &Path, branch: &str) -> Result<Branch, Refusal> {
    let repo = Repo::at(main)?;
    let reference = format!("refs/heads/{branch}");
    if repo
        .git(&["rev-parse", "--verify", "--quiet", &reference])
        .is_err()
        || !repo.made(branch)
    {
        return Ok(Branch::None);
    }
    Ok(match super::unmerged(main, branch)?.is_empty() {
        true => Branch::Merged,
        false => Branch::Unmerged,
    })
}

/// Delete the agent's branch `branch`, unless something is on it that the main checkout
/// `main` does not have or it is checked out. `refs` can write to the repository's refs.
///
/// # Errors
///
/// git refused.
pub fn drop_merged(main: &Path, branch: &str, refs: Sandbox<'_>) -> Result<(), Refusal> {
    if self::branch(main, branch)? == Branch::Merged {
        Repo::at(main)?.drop_branch(branch, refs);
    }
    Ok(())
}

/// Why the working tree at `path` holds something that would be lost with it, as the end
/// of "a worktree with", or `None` when it holds nothing of the kind.
///
/// # Errors
///
/// `path` is not a working tree git can read.
pub fn holds(path: &Path) -> Result<Option<&'static str>, Refusal> {
    let checkout = checkout_of(path)?;
    Ok(
        if checkout.git_dir.join("locked").symlink_metadata().is_ok() {
            Some("a lock on it")
        } else if unfinished(&checkout).is_some() {
            Some("an unfinished merge or rebase")
        } else if !super::dirty_files(path, true)?.is_empty() {
            Some("uncommitted work")
        } else if has_ignored_file(path)? {
            Some("a file that git ignores")
        } else {
            None
        },
    )
}

/// What an agent will start from, once there is room for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub worktree: AgentWorktree,
    /// How many untracked files are in it, which is not counted for a fork. `None` when
    /// nothing was uncommitted, so it starts at `HEAD`.
    pub untracked: Option<usize>,
}

/// Whose worktree it is, with what its branch is named after.
#[derive(Clone, Copy, Debug)]
pub enum Owner<'a> {
    /// An agent called this, if anything.
    Agent(Option<&'a str>),
    /// A fork, with a drawn name below this, and with the files of an earlier turn when
    /// they are given.
    Fork(&'a str, Option<&'a Snapshot>),
}

/// Commit the files of `checkout` as they are now on top of `head`, by way of a copy of its
/// index. `None` when they are the ones `head` has.
pub(super) fn as_now(
    repo: &Repo,
    checkout: &Checkout,
    head: &str,
    message: &str,
    scratch: Scratch<'_>,
    files: Sandbox<'_>,
) -> Result<Option<String>, Refusal> {
    // The copy is made in the sandbox too, because a command could have replaced the
    // index with a link to a file it may not read.
    let own = checkout.git_dir.join("index");
    // A file that was removed is left for git to record: it reads nothing for that.
    let kept: String = repo
        .git(&["ls-files", "-z"])?
        .split_terminator('\0')
        .filter(|file| {
            let path = checkout.root.join(file);
            (scratch.unread)(&path) && path.symlink_metadata().is_ok()
        })
        .flat_map(|file| [file, "\0"])
        .collect();
    if HIDES_FILES {
        let unread = |file: &str| (scratch.unread)(&checkout.root.join(file));
        repo.refuse_changed(&own, scratch.dir, &unread, files)
            .map_err(|refusal| {
                Refusal::new(format!(
                    "the uncommitted changes could not be copied: {refusal}"
                ))
            })?;
    }
    let list = match kept.is_empty() {
        true => None,
        false => Some(scratch.write("unread", &kept).map_err(|error| {
            Refusal::new(format!(
                "the files to leave unread could not be listed: {error}"
            ))
        })?),
    };
    let copied = Copied {
        own: &own,
        copy: &scratch.dir.join("index"),
        unread: list.as_deref(),
    };
    repo.commit(copied, head, message, files)
        .map_err(|refusal| {
            Refusal::new(format!(
                "the uncommitted changes could not be copied: {refusal}"
            ))
        })
}

/// Make the branch that `owner` will work on, at a commit that has the files of `source`'s
/// checkout as they are now. `session` is the fork itself, or the session an agent belongs
/// to. The worktree itself comes later, below `root`.
///
/// # Errors
///
/// `source` is not in a git checkout, has no commit yet or is in the middle of a merge
/// or a rebase, or git refused. Nothing is left behind.
pub fn start(
    source: &Path,
    root: &Path,
    owner: Owner<'_>,
    session: &str,
    scratch: Scratch<'_>,
    run: Sandboxes<'_>,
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
    let group = root.join(checkout.repo_name());
    let (folder, whose, message) = match owner {
        Owner::Agent(_) => (
            group.join(FOLDER),
            "agents",
            "Uncommitted changes, copied for an agent",
        ),
        Owner::Fork(prefix, _) => (
            group.join(prefix),
            "forks",
            "Uncommitted changes, copied for a fork",
        ),
    };
    if folder.join(".git").exists() {
        return Err(Refusal::hinted(
            format!(
                "{} is a worktree, and those of {whose} go inside a folder of that name",
                folder.display()
            ),
            "remove that worktree, or set worktree.root to another folder",
        ));
    }
    let mut untracked = 0;
    let (head, snapshot) = match owner {
        Owner::Fork(_, Some(turn)) => {
            turn.bring(&repo, scratch, run.files)?;
            let snapshot = (turn.commit != turn.head).then(|| turn.commit.clone());
            (turn.head.clone(), snapshot)
        }
        _ => {
            // Only the start of an agent says how many there are.
            if matches!(owner, Owner::Agent(_)) {
                untracked = repo
                    .git(&["ls-files", "--others", "--exclude-standard", "-z"])?
                    .split_terminator('\0')
                    .count();
            }
            let snapshot = as_now(&repo, &checkout, &head, message, scratch, run.files)?;
            (head, snapshot)
        }
    };
    let commit = snapshot.as_ref().unwrap_or(&head);
    let branch = match owner {
        Owner::Agent(label) => repo.make_branch(&folder, label, commit, session, run.refs)?,
        Owner::Fork(prefix, _) => {
            repo.make_fork_branch(&group, prefix, commit, session, run.refs)?
        }
    };
    let worktree = AgentWorktree::new(
        top,
        branch,
        commit.clone(),
        snapshot.is_some().then(|| head.clone()),
    );
    Ok(Start {
        worktree,
        untracked: snapshot.is_some().then_some(untracked),
    })
}

/// What tells the branch of `worktree` from those of other agents.
fn leaf(worktree: &AgentWorktree) -> &str {
    worktree.branch.rsplit('/').next().unwrap_or_default()
}

/// What an agent left behind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Left {
    /// Lines that hold only what Servo chose or counted itself.
    pub facts: Vec<String>,
    /// The files it changed on its branch, by names a command chose.
    pub files: Vec<String>,
    /// The files of its worktree that no commit has as they are, by such names too.
    pub uncommitted: Vec<String>,
}

/// What of a worktree would be lost with it.
#[derive(Debug, Default)]
struct Loose {
    /// The files that are not as the last commit has them.
    files: Vec<String>,
    /// Why the worktree has to stay, as the end of a sentence about it.
    why: Option<String>,
}

/// The worktree and branch of an agent or a fork, as their repository has them now.
#[derive(Debug)]
pub struct Tree<'a> {
    /// The session, when it is the worktree of a fork.
    fork: Option<&'a str>,
    repo: Repo,
    /// Where the repository keeps what it knows of its worktrees.
    records: PathBuf,
    held: &'a AgentWorktree,
    /// Where it goes when it has to be made.
    place: Option<PathBuf>,
    /// Where it is.
    path: Option<PathBuf>,
    /// The checkout it was made from.
    checkout: Checkout,
    /// Below where worktrees go, when that is known.
    root: Option<PathBuf>,
    /// Where it would go or was found, when a link is on the way there.
    linked: Option<PathBuf>,
    /// Another worktree that has its branch checked out.
    elsewhere: Option<PathBuf>,
    /// Whether its branch was gone and a person has one of that name now.
    taken: bool,
}

impl<'a> Tree<'a> {
    /// Look for `held` in its repository, below `root` when that is known. `None` when
    /// the checkout it was made from is gone.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn find(held: &'a AgentWorktree, root: Option<&Path>) -> Result<Option<Self>, Refusal> {
        Self::look(held, root, None)
    }

    /// [`find`](Self::find), for the worktree of the fork `session`.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn of_fork(
        held: &'a AgentWorktree,
        root: Option<&Path>,
        session: &'a str,
    ) -> Result<Option<Self>, Refusal> {
        Self::look(held, root, Some(session))
    }

    fn look(
        held: &'a AgentWorktree,
        root: Option<&Path>,
        fork: Option<&'a str>,
    ) -> Result<Option<Self>, Refusal> {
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
            // git lists a worktree by its real path. Through a link a command made, that
            // is the path of something else.
            if no_link_on_the_way(&place, Some(root), &checkout).is_err() {
                return place;
            }
            match (place.parent().map(fs::canonicalize), place.file_name()) {
                (Some(Ok(parent)), Some(leaf)) => parent.join(leaf),
                _ => place,
            }
        });
        let entries = parse_entries(&repo.git(LIST)?);
        // A person's worktree, also that of a fork, goes to the same folder as an agent's, on
        // a branch that is marked where no command in the sandbox can write.
        let marked = is_servo_branch(source, &held.branch)?;
        let taken = match fork {
            None => marked,
            Some(_) => !marked && branch_exists(source, &held.branch)?,
        };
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
            .filter(|path| path.exists() && !taken);
        // One a link leads to is not this worktree, and nothing is run or written there.
        let unlinked = |at: &Path| no_link_on_the_way(at, root, &checkout).is_ok();
        let linked = root
            .map(|root| root.join(&below))
            .filter(|at| !unlinked(at))
            .or_else(|| path.clone().filter(|at| !unlinked(at)));
        let path = path.filter(|at| unlinked(at));
        let elsewhere = entries
            .iter()
            .find(|entry| {
                Some(&entry.path) != path.as_ref()
                    && on_branch(&entry.path, entry.branch.as_deref())
            })
            .map(|entry| entry.path.clone());
        Ok(Some(Self {
            fork,
            repo,
            records: checkout.common_dir.join("worktrees"),
            held,
            place,
            path,
            elsewhere,
            taken,
            checkout,
            root: root.map(Path::to_path_buf),
            linked,
        }))
    }

    /// The same, made at `place` when it has to be, wherever new ones go now.
    #[must_use]
    pub fn at(mut self, place: &Path) -> Self {
        self.place = Some(place.to_path_buf());
        self
    }

    /// Where the worktree is, when it is there with all its files.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref().filter(|path| !is_marked(path))
    }

    /// Make the worktree on its branch, or on a new one where the agent started when
    /// the branch is gone. It has no files yet, and is marked until
    /// [`settle`](Self::settle). `refs` can write to the repository's refs.
    ///
    /// # Errors
    ///
    /// The branch is checked out somewhere else, or git refused.
    pub fn attach(&self, refs: Sandbox<'_>) -> Result<PathBuf, Refusal> {
        if let Some(half) = &self.path {
            self.take_down(half)?;
        }
        for at in self.linked.iter().chain(&self.place) {
            no_link_on_the_way(at, self.root.as_deref(), &self.checkout)?;
        }
        let branch = &self.held.branch;
        if let Some(other) = &self.elsewhere {
            return Err(Refusal::blocked_worktree(
                format!("{branch} is checked out in {}", other.display()),
                "switch that checkout to another branch",
                other.clone(),
            ));
        }
        if self.taken {
            return Err(Refusal::hinted(
                match self.fork {
                    None => format!("{branch} is not this agent's branch any more"),
                    Some(_) => format!("{branch} is not this fork's branch any more"),
                },
                match self.fork {
                    None => "delete or rename that branch, or start a new agent",
                    Some(_) => "delete or rename that branch, or fork the session again",
                },
            ));
        }
        let place = self
            .place
            .as_ref()
            .ok_or_else(|| Refusal::new("there is no folder to make a worktree in"))?;
        if self.tip().is_none() {
            let reference = format!("refs/heads/{branch}");
            let made = self.fork.map_or(MADE, |_| MADE_FOR_FORK);
            // The last word says that it must not exist.
            let make = ["update-ref", "--create-reflog", "-m", made, &reference];
            self.repo
                .write(&[&make[..], &[&self.held.start, ""]].concat(), refs)?;
            if self.fork.is_some() {
                self.repo.git(&["config", &marker(branch), branch])?;
            }
        }
        if self.records.is_symlink() {
            return Err(Refusal::new(format!(
                "{} is a link, and git would write where it leads",
                self.records.display()
            )));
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
            WORKTREE_MARK,
            "--",
            &place.to_string_lossy(),
            branch,
        ])?;
        // Looked at again, for a link made while git was at work.
        if let Err(refusal) = no_link_on_the_way(place, self.root.as_deref(), &self.checkout) {
            let _ = self.take_down(place);
            return Err(refusal);
        }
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
        let reset = repo.line(&["reset", "--quiet", "--hard", "--no-recurse-submodules"]);
        // The refresh fails for every file that is not there yet. It is run for the
        // ones that are, which the reset then leaves alone.
        let line = match repo.write_protected()? {
            true => format!(
                "{} && {{ {}; {reset}; }}",
                repo.line(&["read-tree", "HEAD"]),
                repo.line(&["update-index", "-q", "--refresh"]),
            ),
            false => reset,
        };
        sandbox(&line).map(drop).map_err(|printed| {
            Refusal::new(format!(
                "the files of the worktree could not be written: {}",
                reason(&printed)
            ))
        })
    }

    /// Keep git from reading again the files at `path` that `unread` names, which the
    /// agent's commands may not read.
    ///
    /// Git reads a file again that is as new as its index, to know whether it changed.
    /// Every file of a checkout written within a second is that new. One that cannot be
    /// read then counts as changed, and what the agent did could not be committed.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn steady(
        &self,
        path: &Path,
        unread: &dyn Fn(&Path) -> bool,
        sandbox: Sandbox<'_>,
    ) -> Result<(), Refusal> {
        let repo = Repo::at(path)?;
        let tracked = repo.git(&["ls-files", "-z"])?;
        let kept: Vec<&str> = tracked
            .split_terminator('\0')
            .filter(|file| unread(&path.join(file)))
            .collect();
        if HIDES_FILES {
            // As many as a command line holds.
            for kept in kept.chunks(500) {
                let args = [&["update-index", "--skip-worktree", "--"], kept].concat();
                repo.write(&args, sandbox)?;
            }
        } else if !kept.is_empty() {
            // An index written in a later second than the files is newer than all of them.
            std::thread::sleep(std::time::Duration::from_secs(1));
            repo.write(
                &[
                    "status",
                    "--porcelain",
                    "--untracked-files=no",
                    "--ignore-submodules=all",
                ],
                sandbox,
            )?;
        }
        Ok(())
    }

    /// Have the branch of the worktree at `path` end on `head`, with the files as
    /// [`fill`](Self::fill) wrote them: what was not committed where they came from is then
    /// not committed here either.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn loosen(&self, path: &Path, head: &str, sandbox: Sandbox<'_>) -> Result<(), Refusal> {
        let args = [
            "reset",
            "--quiet",
            "--mixed",
            "--no-recurse-submodules",
            head,
        ];
        let done = Repo::at(path)?.write(&args, sandbox);
        done.map_err(|refusal| {
            Refusal::new(format!(
                "the uncommitted changes could not be kept as such: {refusal}"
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
                .git(&["worktree", "lock", "--reason", WORKTREE_MARK, &at])?;
        }
        // Forced, because the check git makes otherwise would run the repository's
        // filters out here. Twice, because it is locked.
        self.repo
            .git(&["worktree", "remove", "--force", "--force", "--", &at])
            .map(drop)
    }

    /// Say what the agent left. The worktree goes when `retire` says so or nothing was done
    /// in it, unless that would lose something, such as work that is not committed; the
    /// branch goes when nothing was done, except that of an agent whose worktree could not
    /// be made, `unmade`: it holds what the agent was to start from. Doing this again
    /// changes nothing.
    ///
    /// `looking` is where git can read the worktree, and can write to the folder of the
    /// scratch. Without it nothing in the worktree is known, so it stays. `refs` can write
    /// to the repository's refs.
    ///
    /// # Errors
    ///
    /// git refused. What is there stays.
    pub fn end(
        &self,
        looking: Option<(Scratch<'_>, Sandbox<'_>)>,
        refs: Sandbox<'_>,
        retire: bool,
        unmade: bool,
    ) -> Result<Left, Refusal> {
        let mut path = self.path.as_deref();
        let mut loose = Loose::default();
        if let Some(at) = path {
            if is_marked(at) {
                self.take_down(at)?;
                path = None;
            } else {
                loose = self.loose(at, looking);
            }
        }
        let tip = self.tip();
        let worked = tip.as_ref().filter(|tip| **tip != self.held.start);
        let mut kept = loose.why;
        if let Some(at) = path {
            if kept.is_none() && has_ignored_file(at)? {
                kept = Some(IGNORED.to_owned());
            }
            if kept.is_none() && (retire || worked.is_none()) && self.take_down(at).is_err() {
                kept = Some(STUCK.to_owned());
            }
        }
        let mut left = Left {
            uncommitted: loose.files,
            ..Left::default()
        };
        if let Some(tip) = worked {
            self.describe(tip, &mut left)?;
        } else if unmade {
            left.facts.push(format!(
                "Its worktree could not be made. Branch {} holds what it was to start from.",
                self.held.branch
            ));
        } else if kept.is_none() {
            self.repo.drop_branch(&self.held.branch, refs);
        }
        if let (Some(at), Some(why)) = (path, kept) {
            left.facts.push(format!(
                "Its worktree for branch {} stays at {}, because it {why}.",
                self.held.branch,
                at.display()
            ));
        }
        Ok(left)
    }

    /// The files of the worktree that are not as its last commit has them, by names a
    /// command chose. None when there is no worktree. `files` can read it, and can write to
    /// the folder of `scratch`.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn uncommitted(
        &self,
        scratch: Scratch<'_>,
        files: Sandbox<'_>,
    ) -> Result<Vec<String>, Refusal> {
        let Some(path) = self.path() else {
            return Ok(Vec::new());
        };
        let checkout = Checkout::detect(path)
            .filter(|checkout| checkout.root == path)
            .ok_or_else(|| Refusal::new(format!("{} is no worktree", path.display())))?;
        uncommitted(&checkout, scratch, files).map(|(files, _)| files)
    }

    /// Remove the worktree of a fork that nothing was done in, with its branch, and say
    /// whether it went. What the fork started from stays. `files` can read the worktree.
    ///
    /// It stays when anything in it is not what it started as, or is a file git ignores that
    /// is not in a folder ignored as a whole, since the owner may have put it there. So it does
    /// for a changed copy of an ignored file, wherever that is.
    ///
    /// # Errors
    ///
    /// git refused. What is there stays.
    pub fn end_unused(&self, run: Sandboxes<'_>) -> Result<bool, Refusal> {
        let Some(path) = self.path() else {
            return Ok(false);
        };
        if self.tip().as_deref() != Some(self.held.start.as_str())
            || !self.is_untouched(path, run.files)?
            || has_ignored_file(path)?
        {
            return Ok(false);
        }
        self.take_down(path)?;
        self.drop_fork_branch(run.refs);
        Ok(true)
    }

    /// Whether the checkout at `path` is on its branch with the files of that branch.
    fn is_untouched(&self, path: &Path, files: Sandbox<'_>) -> Result<bool, Refusal> {
        let Some(checkout) = Checkout::detect(path).filter(|checkout| checkout.root == path) else {
            return Ok(false);
        };
        if unfinished(&checkout).is_some() || checkout.branch() != Some(self.held.branch.as_str()) {
            return Ok(false);
        }
        let repo = Repo::at(path)?;
        // A file git was told not to look at says nothing of its changes, and a repository
        // inside this one says nothing of its commits.
        let known = repo.git(&["ls-files", "--stage", "-v", "-z"])?;
        let told = known.split_terminator('\0').all(|entry| {
            entry.starts_with("H ")
                && !(entry.starts_with("H 160000 ")
                    && entry
                        .split_once('\t')
                        .is_some_and(|(_, name)| path.join(name).join(".git").exists()))
        });
        if !told {
            return Ok(false);
        }
        let status = repo.line(&["status", "--porcelain", "--untracked-files=normal"]);
        let line = format!(
            "export GIT_OPTIONAL_LOCKS=0 && changed=$({status}) && \
             if [ -z \"$changed\" ]; then echo {SAME}; fi"
        );
        let printed = files(&line).map_err(|printed| Refusal::new(reason(&printed)))?;
        // Warnings come before it.
        Ok(printed.lines().last() == Some(SAME))
    }

    /// Delete the branch of a fork, and what marks it, unless somebody has it checked out.
    fn drop_fork_branch(&self, refs: Sandbox<'_>) {
        self.repo.drop_branch(&self.held.branch, refs);
        if self.tip().is_none() {
            let _ = self
                .repo
                .git(&["config", "--unset-all", &marker(&self.held.branch)]);
        }
    }

    /// Take back what [`start`] made, for an agent or a fork that was not started after all.
    /// `refs` can write to the repository's refs.
    pub fn forget(&self, refs: Sandbox<'_>) {
        match self.fork {
            None => self.repo.drop_branch(&self.held.branch, refs),
            Some(_) => self.drop_fork_branch(refs),
        }
        self.let_start_go(refs);
    }

    /// Stop keeping the commit that it started from, which nothing will ask for. `refs` can
    /// write to the repository's refs.
    pub fn let_start_go(&self, refs: Sandbox<'_>) {
        let pattern = match self.fork {
            None => format!("{STARTS}/*/{}", leaf(self.held)),
            Some(session) => format!("{FORKS}/{session}/"),
        };
        let kept = self
            .repo
            .git(&["for-each-ref", "--format=%(refname)", &pattern])
            .unwrap_or_default();
        for reference in kept.lines() {
            // One that stays holds a commit and nothing else.
            let _ = self
                .repo
                .write(&["update-ref", "--no-deref", "-d", reference], refs);
        }
    }

    /// Which of `files`, by their paths in the source checkout, the worktree will not
    /// have because the commit it starts from does not.
    ///
    /// # Errors
    ///
    /// git refused.
    pub fn left_out<'f>(&self, files: &[&'f str]) -> Result<Vec<&'f str>, Refusal> {
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let needed: Vec<(&str, Vec<String>)> = files
            .iter()
            .map(|file| (*file, committed_as(&self.repo.dir, file)))
            .collect();
        let paths: Vec<&str> = needed
            .iter()
            .flat_map(|(_, paths)| paths.iter().map(String::as_str))
            .collect();
        let mut there = BTreeSet::new();
        // A few at a time, because a system limits how long one command line may be.
        for some in paths.chunks(500) {
            let mut args = vec!["ls-tree", "-z", "--name-only", &self.held.start, "--"];
            args.extend(some);
            let listed = self.repo.git(&args)?;
            there.extend(listed.split('\0').map(str::to_owned));
        }
        Ok(needed
            .iter()
            .filter(|(_, paths)| !paths.iter().all(|path| there.contains(path.as_str())))
            .map(|(file, _)| *file)
            .collect())
    }

    /// The commit the branch is at.
    pub(super) fn tip(&self) -> Option<String> {
        if self.taken {
            return None;
        }
        let reference = format!("refs/heads/{}", self.held.branch);
        self.repo
            .git(&["rev-parse", "--verify", "--quiet", &reference])
            .ok()
            .map(|tip| tip.trim().to_owned())
    }

    /// What would be lost with the worktree at `path`.
    fn loose(&self, path: &Path, looking: Option<(Scratch<'_>, Sandbox<'_>)>) -> Loose {
        let known = Checkout::detect(path)
            .filter(|checkout| checkout.root == path)
            .zip(looking)
            .and_then(|(checkout, (scratch, files))| {
                let found = uncommitted(&checkout, scratch, files).ok()?;
                Some((checkout, found))
            });
        let Some((checkout, (files, nested))) = known else {
            return Loose {
                files: Vec::new(),
                why: Some(UNREADABLE.to_owned()),
            };
        };
        let why = if unfinished(&checkout).is_some() {
            Some(UNFINISHED.to_owned())
        } else if checkout.branch() != Some(self.held.branch.as_str()) {
            Some(OFF_BRANCH.to_owned())
        } else if !files.is_empty() {
            Some(match files.len() {
                1 => "has 1 file that is not committed".to_owned(),
                many => format!("has {many} files that are not committed"),
            })
        } else {
            nested.then(|| NESTED.to_owned())
        };
        Loose { files, why }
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
        // By whole ids: a command can make a tag of the branch's name or of a short id,
        // which git would take first, and can move the branch once this has been read.
        let take = if picks {
            format!("git -c {NOT_REPLACED} cherry-pick {range}")
        } else {
            let root = quoted(source);
            // Without the flag, the owner's `apply.whitespace` can change the work or
            // refuse it.
            format!(
                "git -C {root} -c {NOT_REPLACED} diff-tree -p --binary {start} {tip} | \
                 git -C {root} apply --whitespace=nowarn"
            )
        };
        left.facts
            .push(format!("To take only its work, run: {take}"));
        Ok(())
    }
}

/// The files of `checkout` that are not as its last commit has them, and whether there is a
/// repository of its own among them, of which a commit holds only an id.
///
/// What git makes to tell stays in the folder of `scratch`, so the repository gets no commit
/// that nobody made.
fn uncommitted(
    checkout: &Checkout,
    scratch: Scratch<'_>,
    files: Sandbox<'_>,
) -> Result<(Vec<String>, bool), Refusal> {
    let objects = scratch.dir.join("objects");
    fs::create_dir_all(&objects).map_err(|error| {
        Refusal::new(format!("could not create {}: {error}", objects.display()))
    })?;
    let repo = Repo::at(&checkout.root)?.with_objects(Some(&objects), &[])?;
    let head = repo.git(HEAD_COMMIT)?.trim().to_owned();
    let message = "The files of an agent, to see what is not committed";
    let now = as_now(&repo, checkout, &head, message, scratch, files)?;
    let changed = match &now {
        None => Vec::new(),
        Some(now) => repo
            .git(&["diff-tree", "-r", "-z", "--name-only", &head, now])?
            .split_terminator('\0')
            .map(str::to_owned)
            .collect(),
    };
    let listed = repo.git(&["ls-tree", "-r", "-z", now.as_ref().unwrap_or(&head)])?;
    let nested = listed
        .split('\0')
        .filter_map(committed)
        .any(|(mode, _, name)| mode == "160000" && checkout.root.join(name).join(".git").exists());
    Ok((changed, nested))
}

/// Whether the worktree at `path` has an ignored file in it that would be missed: one that is
/// not in a folder ignored as a whole, or a [copy](super::include) that is not as it was made,
/// wherever it is. git lists such a folder by its name, with a slash.
fn has_ignored_file(path: &Path) -> Result<bool, Refusal> {
    let Some(copies) = unchanged(path) else {
        return Ok(true);
    };
    let listed = Repo::at(path)?.git(&[
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
    ])?;
    let mut files = listed
        .split_terminator('\0')
        .filter(|entry| !entry.ends_with('/'));
    Ok(files.any(|file| !copies.contains(file)))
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
