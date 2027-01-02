//! Accepted suggestions on a branch of their own, so that the files that are open stay as they
//! are.
//!
//! The commit is made from git's own objects with an index of its own, and nothing is checked
//! out. It starts from the newest state of the default branch that this computer knows. Git
//! never uses the network here.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::git::{Checkout, HostGit, is_branch};
use servo_agent_plugin_sdk::helpers::program::{self, Limits};
use servo_agent_plugin_sdk::{FileDiff, LineSide};

use crate::files;
use crate::suggest::{Does, Edit, diff};

/// How long one git may take.
const GIT: Duration = Duration::from_secs(20);
/// What the branches begin with.
const PREFIX: &str = "reflect/";
/// The most characters of a branch after that.
const SLUG: usize = 48;
/// The most branches of one name that are tried.
const TRIES: usize = 50;
/// Git for "there is none yet".
const NONE: &str = "0000000000000000000000000000000000000000";

/// Where an accepted suggestion is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Made {
    Branch {
        name: String,
        commit: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pull: Option<Opened>,
    },
    /// In the files that were open. What they said before is kept for the last one only.
    Files {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        edits: Vec<Edit>,
    },
}

/// A pull request that Servo opened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Opened {
    pub(crate) number: u64,
    pub(crate) url: String,
}

/// Which branch a commit goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum To<'a> {
    New,
    /// One that is there.
    Last(&'a str),
}

/// The git repository of a project.
#[derive(Clone, Debug)]
pub(crate) struct Repository {
    /// The top of the checkout.
    root: PathBuf,
    /// Where the index of a commit is made.
    scratch: PathBuf,
}

/// What a branch starts from.
#[derive(Debug, PartialEq, Eq)]
struct Base {
    /// What a person calls it, such as `main`.
    name: String,
    commit: String,
    /// Whether it is the branch of an earlier suggestion.
    is_last: bool,
}

/// A commit as it is made again on GitHub.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Commit {
    pub(crate) id: String,
    pub(crate) parent: String,
    pub(crate) parents_tree: String,
    pub(crate) author: Person,
    pub(crate) committer: Person,
    pub(crate) message: String,
    /// The path, the mode, and the text of each file that it changes, without a text for one
    /// that it removes.
    pub(crate) files: Vec<(String, String, Option<String>)>,
    /// The lines that were not there before.
    pub(crate) added: String,
}

/// Who made a commit, and when.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Person {
    pub(crate) name: String,
    pub(crate) email: String,
    /// In seconds since the epoch.
    pub(crate) at: i64,
}

impl Base {
    fn start(name: String, commit: String) -> Self {
        Self {
            name,
            commit,
            is_last: false,
        }
    }
}

type Said<T> = Result<T, String>;

/// `text` as a part of the name of a branch.
fn slug(text: &str) -> String {
    let words = text.split(|c: char| !c.is_ascii_alphanumeric());
    let mut slug = String::new();
    for word in words.filter(|word| !word.is_empty()) {
        if !slug.is_empty() && slug.len() + word.len() >= SLUG {
            break;
        }
        let dash = if slug.is_empty() { "" } else { "-" };
        slug.push_str(dash);
        slug.extend(word.chars().take(SLUG).map(|c| c.to_ascii_lowercase()));
    }
    match slug.is_empty() {
        true => "suggestion".to_owned(),
        false => slug,
    }
}

/// What a commit that `does` this says, in one line.
pub(crate) fn subject(does: &Does, edits: &[Edit], root: &Path) -> String {
    let file = || {
        let file = edits.first().map(|edit| edit.file.as_path());
        let file = file.and_then(|file| file.strip_prefix(root).ok());
        file.map_or_else(
            || "the instructions".to_owned(),
            |it| it.display().to_string(),
        )
    };
    let whole = |what: &str, name: &str, old: &Option<String>| match old {
        None => format!("Add the {what} {name}"),
        Some(_) => format!("Change the {what} {name}"),
    };
    match does {
        Does::Line {
            instead_of: None, ..
        } => format!("Add a line to {}", file()),
        Does::Line { .. } => format!("Correct a line in {}", file()),
        Does::Remove { .. } => format!("Take an old line out of {}", file()),
        Does::Workflow(flow) => whole("workflow", &flow.name, &flow.old),
        Does::Agent(helper) => whole("agent", &helper.name, &helper.old),
        Does::Skill(skill) => whole("skill", &skill.name, &skill.old),
        Does::Rule { .. } | Does::Hook { .. } | Does::Correct(_) => crate::suggest::says(does),
    }
}

/// What a commit and a pull request say below that. None of it is what the owner typed.
pub(crate) fn body(does: &Does) -> String {
    match does {
        Does::Line { line, .. } => line.clone(),
        Does::Remove { from, because } => {
            let (why, other) = because.in_words();
            let other = other
                .map(|other| format!("\n\n{other}"))
                .unwrap_or_default();
            format!("{}\n\n{why}{other}", from.line)
        }
        Does::Workflow(flow) => flow.about.clone(),
        Does::Agent(helper) => helper.about.clone(),
        Does::Skill(skill) => skill.about.clone(),
        Does::Hook { .. } => match does.why() {
            Some((why, Some(entry))) => format!("{why}\n\n{entry}"),
            _ => String::new(),
        },
        Does::Rule { .. } | Does::Correct(_) => String::new(),
    }
}

impl Repository {
    /// The one that `root` is the top of a checkout of. `None` without git.
    pub(crate) fn at(root: &Path, scratch: &Path) -> Said<Option<Self>> {
        let checkout = Checkout::at(root);
        let checkout =
            checkout.map_err(|error| format!("The project's .git cannot be read: {error}"))?;
        Ok(checkout.map(|_| Self {
            root: root.to_path_buf(),
            scratch: scratch.to_path_buf(),
        }))
    }

    /// The branch that is checked out.
    pub(crate) fn open(&self) -> Option<String> {
        Checkout::at(&self.root).ok().flatten()?.branch
    }

    /// The path of `file` from the top, which a link can lead to as well.
    fn within<'a>(&self, file: &'a Path) -> Option<&'a Path> {
        let named = file.strip_prefix(&self.root).ok();
        named.or_else(|| file.strip_prefix(self.root.canonicalize().ok()?).ok())
    }

    /// Run git, with `index` as its index, and give what it printed.
    fn run(&self, args: &[&str], stdin: &[u8], index: Option<&Path>) -> Said<Vec<u8>> {
        let ran = self.ran(args, stdin, index)?;
        match ran.success() {
            true => Ok(ran.stdout),
            false => {
                let said = String::from_utf8_lossy(&ran.stderr);
                let said = said.lines().find(|line| !line.trim().is_empty());
                let said = said.unwrap_or("it did not say why");
                Err(format!("git could not do it: {}", crate::line(said, 300)))
            }
        }
    }

    fn ran(&self, args: &[&str], stdin: &[u8], index: Option<&Path>) -> Said<program::Ran> {
        let command = HostGit::at(&self.root).command(args);
        let mut command = command.map_err(|missing| missing.to_string())?;
        // GitHub keeps times in UTC, so a commit has the same name there only when it does too.
        let now = format!("@{} +0000", crate::kept::now());
        command.env("GIT_AUTHOR_DATE", &now);
        command.env("GIT_COMMITTER_DATE", &now);
        if let Some(index) = index {
            command.env("GIT_INDEX_FILE", index);
        }
        program::run(command, stdin, Limits::new(GIT)).map_err(|error| error.to_string())
    }

    fn text(&self, args: &[&str]) -> Said<String> {
        let said = self.run(args, b"", None)?;
        let said = String::from_utf8(said).map_err(|_| "git printed no text".to_owned())?;
        Ok(said.trim_end_matches('\n').to_owned())
    }

    /// The commit that `name` is, when there is one.
    fn commit(&self, name: &str) -> Option<String> {
        let wanted = format!("{name}^{{commit}}");
        let found = self.text(&[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &wanted,
        ]);
        found.ok().filter(|id| !id.is_empty())
    }

    /// What `origin` takes pull requests for, such as `main`.
    pub(crate) fn default_branch(&self) -> Option<String> {
        let head = self.text(&["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"]);
        let head = head.ok();
        let named = head.as_deref();
        let named = named.and_then(|head| head.strip_prefix("refs/remotes/origin/"));
        // The one it names can have been renamed since.
        let is_there = |name: &&str| {
            is_branch(name)
                && self
                    .commit(&format!("refs/remotes/origin/{name}"))
                    .is_some()
        };
        let mut all = named.into_iter().chain(["main", "master"]);
        all.find(is_there).map(str::to_owned)
    }

    fn base(&self) -> Said<Base> {
        if let Some(name) = self.default_branch()
            && let Some(commit) = self.commit(&format!("refs/remotes/origin/{name}"))
        {
            return Ok(Base::start(name, commit));
        }
        for name in ["main", "master"] {
            if let Some(commit) = self.commit(&format!("refs/heads/{name}")) {
                return Ok(Base::start(name.to_owned(), commit));
            }
        }
        let commit = self.commit("HEAD");
        let commit = commit.ok_or("The project has no commit to start a branch from")?;
        let name = self.open().unwrap_or_else(|| "the last commit".to_owned());
        Ok(Base::start(name, commit))
    }

    fn is_taken(&self, branch: &str) -> bool {
        ["refs/heads", "refs/remotes/origin"]
            .iter()
            .any(|at| self.commit(&format!("{at}/{branch}")).is_some())
    }

    /// What a new branch for something called `title` is called.
    pub(crate) fn free(&self, title: &str) -> Said<String> {
        let name = format!("{PREFIX}{}", slug(title));
        let more = (2..=TRIES).map(|count| format!("{name}-{count}"));
        let mut names = std::iter::once(name.clone()).chain(more);
        names
            .find(|name| !self.is_taken(name))
            .ok_or_else(|| format!("There are {TRIES} branches called {name} already"))
    }

    /// Whether another suggestion can go on `branch`: it is there, and nobody works in it.
    pub(crate) fn takes_more(&self, branch: &str) -> bool {
        is_branch(branch)
            && self.commit(&format!("refs/heads/{branch}")).is_some()
            && !self.is_checked_out(branch)
            && !self.is_another(branch)
    }

    /// Whether `branch` is only another name for one that is not Servo's.
    fn is_another(&self, branch: &str) -> bool {
        let named = format!("refs/heads/{branch}");
        self.text(&["symbolic-ref", "--quiet", &named]).is_ok()
    }

    fn is_checked_out(&self, branch: &str) -> bool {
        let line = format!("branch refs/heads/{branch}");
        // When git cannot tell, somebody could work there.
        self.text(&["worktree", "list", "--porcelain"])
            .map_or(true, |all| all.lines().any(|one| one == line))
    }

    /// What `commit` has at `path`, with its mode.
    fn file(&self, commit: &str, path: &str) -> Said<Option<(String, String)>> {
        let tree = self.run(&["ls-tree", "-z", commit, "--", path], b"", None)?;
        let tree = String::from_utf8_lossy(&tree).into_owned();
        let Some(entry) = tree.split('\0').find(|entry| !entry.is_empty()) else {
            return Ok(None);
        };
        let (about, _) = entry
            .split_once('\t')
            .ok_or("git listed nothing readable")?;
        let about: Vec<&str> = about.split(' ').collect();
        let [mode, "blob", id] = about[..] else {
            return Err(format!("{path} is no file there"));
        };
        if !mode.starts_with("100") {
            return Err(format!("{path} is a link there"));
        }
        let text = self.run(&["cat-file", "blob", id], b"", None)?;
        let text = String::from_utf8(text).map_err(|_| format!("{path} is no text there"))?;
        Ok(Some((mode.to_owned(), text)))
    }

    /// What the file of `edit` says with that change, where it says `there` now.
    fn merged(
        &self,
        scratch: &Path,
        on: &Base,
        path: &str,
        edit: &Edit,
        there: Option<&str>,
    ) -> Said<String> {
        let (on, other) = (&on.name, on.is_last);
        let other = match other {
            true => "Use a new branch instead.",
            false => "Accept it into your open files instead.",
        };
        match (&edit.old, there) {
            (old, there) if old.as_deref() == there => Ok(edit.new.clone()),
            (None, Some(_)) => Err(format!("{on} has another file {path} already. {other}")),
            (Some(_), None) => Err(format!("{on} has no file {path}. {other}")),
            (None, None) => Ok(edit.new.clone()),
            (Some(old), Some(there)) => {
                // Two lines that are only added in one place both stay.
                let adds = path.ends_with(".md") && !removes(edit);
                let (was, new) = match adds {
                    true => without_own(old, &edit.new, there),
                    false => (old.clone(), edit.new.clone()),
                };
                let sides = [("there", there), ("old", &*was), ("new", &*new)];
                let mut paths = Vec::new();
                for (name, text) in sides {
                    let file = scratch.join(name);
                    fs::write(&file, text).map_err(|error| error.to_string())?;
                    paths.push(file.to_string_lossy().into_owned());
                }
                let args = [
                    "merge-file",
                    if adds { "--union" } else { "--diff3" },
                    "-p",
                    "-q",
                    "--",
                    &paths[0],
                    &paths[1],
                    &paths[2],
                ];
                let ran = self.ran(&args, b"", None)?;
                match (ran.success(), String::from_utf8(ran.stdout)) {
                    // Nothing goes along that the owner did not read as a part of this change.
                    (true, Ok(text)) if changes(there, &text) == changes(old, &edit.new) => {
                        Ok(text)
                    }
                    _ => Err(format!("{path} says something else there on {on}. {other}")),
                }
            }
        }
    }

    /// Commit `edits` with `message` to a branch, without touching a file of the checkout. A
    /// new one is called `title`. Gives the branch and the commit.
    pub(crate) fn add(
        &self,
        to: To<'_>,
        title: &str,
        edits: &[Edit],
        message: &str,
    ) -> Said<(String, String)> {
        let (branch, base, was) = match to {
            To::New => (self.free(title)?, self.base()?, NONE.to_owned()),
            To::Last(branch) => {
                let tip = self.commit(&format!("refs/heads/{branch}"));
                let tip = tip.filter(|_| self.takes_more(branch));
                let tip = tip.ok_or_else(|| {
                    format!("{branch} is gone, or it is open somewhere. Use a new branch")
                })?;
                let (name, commit) = (branch.to_owned(), tip.clone());
                let base = Base {
                    name,
                    commit,
                    is_last: true,
                };
                (branch.to_owned(), base, tip)
            }
        };
        let scratch = Scratch::new(&self.scratch).map_err(|error| error.to_string())?;
        let index = scratch.0.join("index");
        self.run(&["read-tree", &base.commit], b"", Some(&index))?;
        for edit in edits {
            let path = self.within(&edit.file);
            let path =
                path.ok_or_else(|| format!("{} is not in the project", edit.file.display()))?;
            let path = path.to_str().ok_or("The name of the file is no text")?;
            let there = self.file(&base.commit, path)?;
            let (mode, there) = match there {
                Some((mode, text)) => (mode, Some(text)),
                None => ("100644".to_owned(), None),
            };
            let text = self.merged(&scratch.0, &base, path, edit, there.as_deref())?;
            let id = self.run(&["hash-object", "-w", "--stdin"], text.as_bytes(), None)?;
            let id = String::from_utf8_lossy(&id).trim().to_owned();
            let entry = format!("{mode},{id},{path}");
            let args = ["update-index", "--add", "--cacheinfo", &entry];
            self.run(&args, b"", Some(&index))?;
        }
        let tree = self.run(&["write-tree"], b"", Some(&index))?;
        let tree = String::from_utf8_lossy(&tree).trim().to_owned();
        if self.text(&["rev-parse", &format!("{}^{{tree}}", base.commit)])? == tree {
            return Err(format!("{} has it already", base.name));
        }
        let args = ["commit-tree", &tree, "-p", &base.commit];
        let commit = self.run(&args, message.trim().as_bytes(), None)?;
        let commit = String::from_utf8_lossy(&commit).trim().to_owned();
        let named = format!("refs/heads/{branch}");
        let why = "-m";
        let args = [
            "update-ref",
            "--no-deref",
            why,
            "Accepted in Servo",
            &named,
            &commit,
            &was,
        ];
        self.run(&args, b"", None)?;
        Ok((branch, commit))
    }

    fn why_it_stays(&self, branch: &str, commit: &str) -> Option<String> {
        let tip = is_branch(branch).then(|| self.commit(&format!("refs/heads/{branch}")));
        match tip.flatten() {
            None => Some(format!("The branch {branch} is gone")),
            Some(tip) if tip != commit => Some(format!("{branch} has later commits")),
            Some(_) if self.is_another(branch) => Some(format!("{branch} is another branch now")),
            Some(_) if self.is_checked_out(branch) => Some(format!("{branch} is open somewhere")),
            Some(_)
                if self
                    .commit(&format!("refs/remotes/origin/{branch}"))
                    .is_some() =>
            {
                Some(format!("{branch} is pushed already"))
            }
            Some(_) => None,
        }
    }

    /// Take `commit` off `branch`, and the branch away when it has nothing else.
    pub(crate) fn take_back(&self, branch: &str, commit: &str, is_last: bool) -> Said<()> {
        if let Some(why) = self.why_it_stays(branch, commit) {
            return Err(why);
        }
        let named = format!("refs/heads/{branch}");
        match is_last {
            true => self.run(
                &["update-ref", "--no-deref", "-d", &named, commit],
                b"",
                None,
            )?,
            false => {
                let parent = self.commit(&format!("{commit}^"));
                let parent = parent.ok_or("The commit has nothing before it")?;
                self.run(
                    &["update-ref", "--no-deref", &named, &parent, commit],
                    b"",
                    None,
                )?
            }
        };
        Ok(())
    }

    /// The last commit of `branch`.
    pub(crate) fn tip(&self, branch: &str) -> Said<String> {
        let tip = is_branch(branch).then(|| self.commit(&format!("refs/heads/{branch}")));
        tip.flatten()
            .ok_or_else(|| format!("The branch {branch} is gone"))
    }

    /// The commits up to `tip` that `origin` has none of, the first first. Each has to be one
    /// of `accepted`, or something that the owner did not accept would go along.
    pub(crate) fn to_push(&self, tip: &str, accepted: &[String]) -> Said<Vec<Commit>> {
        let most = format!("--max-count={}", accepted.len() + 1);
        let args = [
            "rev-list",
            "--reverse",
            &most,
            tip,
            "--not",
            "--remotes=origin",
        ];
        let ids = self.text(&args)?;
        let ids: Vec<&str> = ids.lines().collect();
        if !ids.iter().all(|id| accepted.iter().any(|one| one == id)) {
            return Err(
                "The branch has commits that are not on GitHub and that you did not accept here. \
                 Push it yourself, and then create the pull request"
                    .to_owned(),
            );
        }
        ids.iter().map(|id| self.read(id)).collect()
    }

    fn read(&self, id: &str) -> Said<Commit> {
        let raw = self.run(&["cat-file", "commit", id], b"", None)?;
        let raw = String::from_utf8(raw).map_err(|_| "A commit is no text".to_owned())?;
        let unlike =
            || format!("Servo did not make the commit {id:.7}, so push the branch yourself");
        let (head, message) = raw.split_once("\n\n").ok_or_else(unlike)?;
        let fields: Vec<(&str, &str)> = head
            .lines()
            .filter_map(|line| line.split_once(' '))
            .collect();
        // A merge, a signature, or another encoding is somebody else's.
        let [
            ("tree", _),
            ("parent", parent),
            ("author", author),
            ("committer", committer),
        ] = fields[..]
        else {
            return Err(unlike());
        };
        let person = |said: &str| {
            let (name, rest) = said.split_once(" <")?;
            let (email, when) = rest.split_once("> ")?;
            let (at, zone) = when.split_once(' ')?;
            Some(Person {
                name: name.to_owned(),
                email: email.to_owned(),
                at: at.parse().ok().filter(|_| zone == "+0000")?,
            })
        };
        let args = [
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--name-only",
            "--no-commit-id",
            id,
        ];
        let paths = self.run(&args, b"", None)?;
        let paths = String::from_utf8(paths).map_err(|_| unlike())?;
        let (mut changed, mut added) = (Vec::new(), String::new());
        for path in paths.split('\0').filter(|path| !path.is_empty()) {
            let (was, now) = (self.file(parent, path)?, self.file(id, path)?);
            let was = was.map(|(_, text)| text).unwrap_or_default();
            let there: BTreeSet<&str> = was.lines().collect();
            for line in now.iter().flat_map(|(_, text)| text.lines()) {
                if !there.contains(line) {
                    added.push_str(line);
                    added.push('\n');
                }
            }
            changed.push(match now {
                Some((mode, text)) => (path.to_owned(), mode, Some(text)),
                None => (path.to_owned(), "100644".to_owned(), None),
            });
        }
        Ok(Commit {
            id: id.to_owned(),
            parent: parent.to_owned(),
            parents_tree: self.text(&["rev-parse", &format!("{parent}^{{tree}}")])?,
            author: person(author).ok_or_else(unlike)?,
            committer: person(committer).ok_or_else(unlike)?,
            message: message.to_owned(),
            files: changed,
            added,
        })
    }

    /// Note that `origin` has `branch` at `commit` now.
    pub(crate) fn is_pushed(&self, branch: &str, commit: &str) {
        let named = format!("refs/remotes/origin/{branch}");
        // The next fetch says it as well.
        let _ = self.run(&["update-ref", "--no-deref", &named, commit], b"", None);
    }
}

/// `old` and `new`, which only has more lines, without the lines of `old` that `there` does not
/// have.
fn without_own(old: &str, new: &str, there: &str) -> (String, String) {
    let known: BTreeSet<&str> = there.lines().collect();
    let mut left = old.lines().peekable();
    let (mut was, mut now) = (String::new(), String::new());
    for line in new.lines() {
        let is_old = left.next_if_eq(&line).is_some();
        for (text, has) in [(&mut was, is_old), (&mut now, true)] {
            if has && (!is_old || known.contains(line)) {
                text.push_str(line);
                text.push('\n');
            }
        }
    }
    (was, now)
}

/// How many more or fewer times `new` has each line than `old`.
fn changes<'a>(old: &'a str, new: &'a str) -> BTreeMap<&'a str, i64> {
    let mut lines = BTreeMap::new();
    for (text, count) in [(old, -1), (new, 1)] {
        for line in text.lines() {
            *lines.entry(line).or_default() += count;
        }
    }
    lines.retain(|_, count| *count != 0);
    lines
}

/// Whether `edit` takes a line away or changes one.
fn removes(edit: &Edit) -> bool {
    let FileDiff::Hunks { hunks } = diff(edit) else {
        return true;
    };
    let mut lines = hunks.iter().flat_map(|hunk| &hunk.lines);
    lines.any(|line| line.side == LineSide::Before)
}

/// A folder for one commit, which goes with this.
struct Scratch(PathBuf);

impl Scratch {
    fn new(under: &Path) -> io::Result<Self> {
        static LAST: AtomicU64 = AtomicU64::new(0);
        files::private_dir(under)?;
        let count = LAST.fetch_add(1, Ordering::Relaxed);
        let folder = under.join(format!("commit-{}-{count}", std::process::id()));
        // One that an earlier process with this number left.
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder)?;
        Ok(Self(folder))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
pub(crate) mod tests;
