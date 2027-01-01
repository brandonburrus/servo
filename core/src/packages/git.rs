//! Fetching a package with git, from a repository that nothing is known about.
//!
//! Git runs with the owner's own settings, because those hold the credentials for a private
//! repository, and with everything taken away that would let the repository or the
//! environment run something. A commit's files are read out of the object store one by one
//! and never checked out, so no filter, attribute, or hook has a say in what is written.

use std::ffi::OsStr;
use std::io::{BufRead as _, BufReader, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use jiff::Timestamp;
use servo_agent_plugin_sdk::helpers::program;

use super::files::{Findings, Writer};
use super::source::{Address, Ref, check_ref, shortened_commit, whole_commit};
use super::{PackageError, files};

/// The longest output of a git command that lists something.
const MAX_LIST_BYTES: u64 = 64 * 1024 * 1024;
/// The longest target of a link.
const MAX_LINK_BYTES: u64 = 4096;
/// How many links one after another are followed to a file.
const MAX_LINKS: usize = 8;

/// The one protocol that a repository is fetched over.
const PROTOCOL: &str = "https";

/// A bare copy of the part of a repository that was asked for.
#[derive(Clone, Debug)]
pub(super) struct Fetched {
    dir: PathBuf,
    protocol: &'static str,
    /// The commit whose files are the package, as its whole SHA.
    pub(super) commit: String,
    /// The branch it was the newest of, or the tag that named it.
    pub(super) reached: Reached,
    /// When the commit says that it was made.
    pub(super) date: Option<Timestamp>,
}

/// What led to a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Reached {
    Branch(String),
    Tag(String),
    /// The owner, or a list, named the commit itself.
    Commit,
}

/// The branches and tags of a repository, and the commit or tag object of each.
struct Remote {
    /// The branch that `HEAD` stands for.
    default: Option<String>,
    refs: Vec<(String, String)>,
}

impl Remote {
    fn of(&self, name: &str) -> Option<&str> {
        let found = self.refs.iter().find(|(known, _)| known == name);
        found.map(|(_, commit)| commit.as_str())
    }

    /// A branch or a tag whose commit is `commit`.
    fn at(&self, commit: &str) -> Option<&str> {
        let found = self.refs.iter().find(|(_, known)| known == commit);
        found.map(|(name, _)| name.strip_suffix("^{}").unwrap_or(name))
    }
}

/// Fetch the commit that `at` names from `address`, into folders below `scratch`.
pub(super) fn fetch(scratch: &Path, address: &Address, at: &Ref) -> Result<Fetched, PackageError> {
    fetching(scratch, address).run(at)
}

/// Fetch `commit` from `address`, when what `at` names is that commit or comes after it.
pub(super) fn fetch_within(
    scratch: &Path,
    address: &Address,
    at: &Ref,
    commit: &str,
) -> Result<Fetched, PackageError> {
    fetching(scratch, address).within(at, commit)
}

fn fetching<'a>(scratch: &'a Path, address: &'a Address) -> Fetching<'a> {
    let protocol = match cfg!(any(test, feature = "testing")) {
        true if address.as_str().starts_with("file://") => "file",
        _ => PROTOCOL,
    };
    let mut fetching = Fetching {
        scratch,
        address,
        protocol,
        kept: false,
    };
    fetching.kept = fetching.is_sent_elsewhere();
    fetching
}

struct Fetching<'a> {
    scratch: &'a Path,
    address: &'a Address,
    protocol: &'static str,
    /// Whether git is held to the address as it is written, against the owner's settings.
    kept: bool,
}

impl Fetching<'_> {
    /// Whether the owner's settings (`url.<base>.insteadOf`) turn the address into one of
    /// another protocol, such as `ssh`. One that stays on `https` is theirs to choose: it can
    /// be a mirror, or hold a login.
    fn is_sent_elsewhere(&self) -> bool {
        let mut ask = git(self.scratch, self.protocol);
        ask.args(["ls-remote", "--get-url", "--", self.address.as_str()]);
        let scheme = format!("{}://", self.protocol);
        run(ask).is_ok_and(|url| !url.starts_with(&scheme))
    }

    /// `git` with the owner's settings, for the network.
    fn command(&self) -> Command {
        let mut command = git(self.scratch, self.protocol);
        if self.kept {
            // Git goes by the longest address that fits, and none is longer than the whole.
            let address = self.address.as_str();
            command
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", format!("url.{address}.insteadOf"))
                .env("GIT_CONFIG_VALUE_0", address);
        }
        command
    }

    fn run(&self, at: &Ref) -> Result<Fetched, PackageError> {
        let remote = self.remote()?;
        if let Ref::Commit(commit) = at {
            return self.commit(&remote, commit);
        }
        let (reached, name) = self.named(&remote, at)?;
        let sha = remote.of(&name).unwrap_or_default();
        let dir = self.init("repository", sha.len())?;
        self.fetch_into(
            &dir,
            &["--depth=1"],
            &[&format!("+{name}:refs/servo/fetched")],
        )?;
        self.fetched(dir, "refs/servo/fetched", reached)
    }

    /// What `at` stands for, and the whole name of the branch or tag.
    fn named(&self, remote: &Remote, at: &Ref) -> Result<(Reached, String), PackageError> {
        Ok(match at {
            Ref::Default => {
                let branch = remote.default.clone().ok_or_else(|| {
                    self.failed("it has no default branch", "name a branch after an @")
                })?;
                let name = format!("refs/heads/{branch}");
                (Reached::Branch(branch), name)
            }
            Ref::Named(written) => {
                let tag = format!("refs/tags/{written}");
                let branch = format!("refs/heads/{written}");
                if remote.of(&tag).is_some() {
                    (Reached::Tag(written.clone()), tag)
                } else if remote.of(&branch).is_some() {
                    (Reached::Branch(written.clone()), branch)
                } else if shortened_commit(written) {
                    return Err(self.failed(
                        &format!(
                            "{written} is a shortened commit, and another commit can be made to \
                             match it. Write all 40 digits"
                        ),
                        "write all 40 digits of the commit, or the name of a tag or a branch",
                    ));
                } else {
                    return Err(self.failed(
                        &format!("it has no branch and no tag called {written}"),
                        "check the name after the @",
                    ));
                }
            }
            Ref::Branch(branch) => {
                let name = format!("refs/heads/{branch}");
                if remote.of(&name).is_none() {
                    return Err(self.failed(
                        &format!("it has no branch called {branch} any more"),
                        "remove the plugin, and add it again",
                    ));
                }
                (Reached::Branch(branch.clone()), name)
            }
            Ref::Commit(commit) => (Reached::Commit, commit.clone()),
        })
    }

    fn within(&self, at: &Ref, commit: &str) -> Result<Fetched, PackageError> {
        let remote = self.remote()?;
        let (reached, name) = self.named(&remote, at)?;
        // A tag can have an object of its own, and then the commit is under the other name.
        let is_it = |name: &str| remote.of(name) == Some(commit);
        if name != commit && !is_it(&name) && !is_it(&format!("{name}^{{}}")) {
            let history = self.init("history", commit.len())?;
            let followed = "refs/servo/followed";
            let what = format!("+{name}:{followed}");
            self.fetch_into(&history, &["--filter=blob:none"], &[&what])?;
            let mut contained = self.git(&history);
            contained.args(["merge-base", "--is-ancestor", commit, followed]);
            self.text(contained)?;
        }
        let dir = self.init("repository", commit.len())?;
        if self.fetch_into(&dir, &["--depth=1"], &[commit]).is_err() {
            // Not every server gives out a commit that no branch or tag names.
            let what = format!("+{name}:refs/servo/followed");
            self.fetch_into(&dir, &[], &[&what])?;
        }
        self.fetched(dir, commit, reached)
    }

    /// Fetch `commit` alone, once it is known to be on a branch or a tag. GitHub answers for
    /// the commits of every fork as well, so that it can be fetched says nothing.
    fn commit(&self, remote: &Remote, commit: &str) -> Result<Fetched, PackageError> {
        if let Some(name) = remote.at(commit) {
            let dir = self.init("repository", commit.len())?;
            let name = format!("+{name}:refs/servo/fetched");
            self.fetch_into(&dir, &["--depth=1"], &[&name])?;
            return self.held_to(dir, commit);
        }
        let everything = ["+refs/heads/*:refs/heads/*", "+refs/tags/*:refs/tags/*"];
        let history = self.init("history", commit.len())?;
        // The commits and folders, without what is in the files.
        self.fetch_into(&history, &["--filter=blob:none"], &everything)?;
        let mut known = self.git(&history);
        known.args([
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            "--contains",
            commit,
        ]);
        // Git fails when it does not have the commit at all.
        let on = known
            .output()
            .is_ok_and(|found| found.status.success() && !found.stdout.trim_ascii().is_empty());
        if !on {
            return Err(self.failed(
                &format!("the commit {commit} is not on a branch or a tag of it"),
                "name a commit of the repository itself, not one of a fork",
            ));
        }
        let dir = self.init("repository", commit.len())?;
        if self.fetch_into(&dir, &["--depth=1"], &[commit]).is_err() {
            // Not every server gives out a commit that no branch or tag names.
            self.fetch_into(&dir, &[], &everything)?;
        }
        self.held_to(dir, commit)
    }

    fn held_to(&self, dir: PathBuf, commit: &str) -> Result<Fetched, PackageError> {
        self.fetched(dir, commit, Reached::Commit)
    }

    fn fetched(&self, dir: PathBuf, name: &str, reached: Reached) -> Result<Fetched, PackageError> {
        let mut parse = self.git(&dir);
        parse.args(["rev-parse", "--verify", "--quiet", "--end-of-options"]);
        parse.arg(format!("{name}^{{commit}}"));
        let commit = self.text(parse)?;
        let commit = whole_commit(commit.trim())
            .ok_or_else(|| self.failed("it did not send the commit", "try again"))?;
        let mut fetched = Fetched {
            dir,
            protocol: self.protocol,
            commit,
            reached,
            date: None,
        };
        fetched.date = fetched.commit_date();
        Ok(fetched)
    }

    fn remote(&self) -> Result<Remote, PackageError> {
        let mut list = self.command();
        list.args(["ls-remote", "--symref", "--", self.address.as_str()]);
        list.args(["HEAD", "refs/heads/*", "refs/tags/*"]);
        let mut remote = Remote {
            default: None,
            refs: Vec::new(),
        };
        for line in self.text(list)?.lines() {
            let Some((value, name)) = line.split_once('\t') else {
                continue;
            };
            if let Some(branch) = value.strip_prefix("ref: refs/heads/") {
                if name == "HEAD" && check_ref(branch).is_ok() {
                    remote.default = Some(branch.to_owned());
                }
            } else if let Some(commit) = whole_commit(value)
                && (name.starts_with("refs/heads/") || name.starts_with("refs/tags/"))
                && check_ref(name.strip_suffix("^{}").unwrap_or(name)).is_ok()
            {
                remote.refs.push((name.to_owned(), commit));
            }
        }
        if remote.refs.is_empty() {
            return Err(self.failed("it is empty", "check the address"));
        }
        Ok(remote)
    }

    /// A new bare repository for hashes of `digits`, without the templates of this machine,
    /// which can hold hooks.
    fn init(&self, name: &str, digits: usize) -> Result<PathBuf, PackageError> {
        let dir = self.scratch.join(name);
        let mut init = self.command();
        init.args(["init", "--quiet", "--bare", "--template="]);
        if digits == 64 {
            init.arg("--object-format=sha256");
        }
        init.arg("--").arg(&dir);
        self.text(init)?;
        Ok(dir)
    }

    fn fetch_into(&self, dir: &Path, how: &[&str], what: &[&str]) -> Result<(), PackageError> {
        let mut fetch = self.git(dir);
        fetch.args(["fetch", "--quiet", "--no-tags", "--no-recurse-submodules"]);
        fetch.args(["--no-write-fetch-head", "--no-auto-maintenance"]);
        fetch
            .args(how)
            .arg("--")
            .arg(self.address.as_str())
            .args(what);
        self.text(fetch).map(drop)
    }

    fn git(&self, dir: &Path) -> Command {
        let mut command = self.command();
        command.arg("--git-dir").arg(dir);
        command
    }

    fn text(&self, command: Command) -> Result<String, PackageError> {
        run(command).map_err(|problem| {
            let refused = problem.contains("not allowed") || problem.contains("transport '");
            let hint = if refused {
                "your git settings send this address to another protocol, and Servo fetches over \
                 https alone"
            } else if self.kept {
                "check the address. Your git settings use another protocol for it, and Servo \
                 fetches over https alone, so a private repository needs an https login in git, \
                 such as from gh auth setup-git"
            } else {
                "check the address, and that git can fetch it without asking for a login"
            };
            self.failed(&problem, hint)
        })
    }

    fn failed(&self, problem: &str, hint: &str) -> PackageError {
        PackageError::new(
            format!("{} could not be fetched: {problem}", self.address),
            hint,
        )
    }
}

impl Fetched {
    fn git(&self) -> Command {
        let scratch = self.dir.parent().unwrap_or(&self.dir);
        let mut command = git(scratch, self.protocol);
        command.arg("--git-dir").arg(&self.dir);
        command
    }

    /// The date in the commit, read from its text: `git show` can run programs that the
    /// owner's settings name.
    fn commit_date(&self) -> Option<Timestamp> {
        let mut show = self.git();
        show.args(["cat-file", "commit", &self.commit]);
        let text = run(show).ok()?;
        let line = text.lines().find(|line| line.starts_with("committer "))?;
        let seconds = line.rsplit(' ').nth(1)?.parse().ok()?;
        Timestamp::from_second(seconds).ok()
    }

    /// The text of the file at `path`, or `None` when the commit has no such file.
    ///
    /// A link is followed to another file of the commit, because the list of one agent can be
    /// a link to that of another.
    pub(super) fn read_text(&self, path: &str) -> Result<Option<String>, String> {
        let mut path = path.to_owned();
        for _ in 0..MAX_LINKS {
            match self.read_entry(&path)? {
                None => return Ok(None),
                Some((false, text)) => return Ok(Some(text)),
                Some((true, target)) => path = linked(&path, &target)?,
            }
        }
        Err("it is a link that leads to more links".to_owned())
    }

    /// The text of the entry at `path`, and whether it is a link, whose text is its target.
    fn read_entry(&self, path: &str) -> Result<Option<(bool, String)>, String> {
        let mut tree = self.git();
        tree.args(["ls-tree", "-z", "--full-tree", &self.commit, "--", path]);
        let listing = run_bytes(tree)?;
        let entry = listing.split(|byte| *byte == 0).find_map(Entry::parse);
        let Some(entry) = entry.filter(|entry| entry.kind == "blob" && entry.path == path) else {
            return Ok(None);
        };
        let mut blobs = Blobs::start(self.git())?;
        let mut bytes = Vec::new();
        let mut blob = blobs.open(entry.sha)?;
        if blob.length > 1024 * 1024 {
            return Err("it is larger than 1 MiB".to_owned());
        }
        blob.read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        let is_link = entry.mode == "120000";
        String::from_utf8(bytes)
            .map(|text| Some((is_link, text)))
            .map_err(|_| "it is not valid UTF-8".to_owned())
    }

    /// Write the files in `folder` of the commit to `to`, which must not exist.
    pub(super) fn write(&self, folder: &str, to: &Path) -> Result<Findings, PackageError> {
        let refuse = |problem: String| {
            PackageError::new(
                format!("the package cannot be installed: {problem}"),
                "report it to whoever publishes the package",
            )
        };
        let mut tree = self.git();
        tree.args(["ls-tree", "-r", "-z", "--full-tree"]);
        tree.arg(format!("{}:{folder}", self.commit));
        let listing = run_bytes(tree)
            .map_err(|_| refuse(format!("the repository has no folder {folder}")))?;
        let mut writer = Writer::new(to)?;
        let mut blobs = Blobs::start(self.git()).map_err(refuse)?;
        for entry in listing
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let entry = Entry::parse(entry)
                .ok_or_else(|| refuse("it has a name that is not valid UTF-8".to_owned()))?;
            if entry.mode == "160000" {
                writer.findings.submodules.push(entry.path.to_owned());
                continue;
            }
            let mut blob = blobs.open(entry.sha).map_err(refuse)?;
            let length = blob.length;
            match entry.mode {
                "120000" if length > MAX_LINK_BYTES => {
                    return Err(refuse(format!("the link {} is too long", entry.path)));
                }
                "120000" => {
                    let mut target = String::new();
                    blob.read_to_string(&mut target)
                        .map_err(|error| refuse(format!("the link {}: {error}", entry.path)))?;
                    writer.link(entry.path, &target)?;
                }
                mode => {
                    writer.file(entry.path, mode == "100755", &mut blob, Some(length))?;
                }
            }
        }
        writer.finish()
    }
}

/// Where the link at `path` leads that has `target` in it, when that is in the repository.
fn linked(path: &str, target: &str) -> Result<String, String> {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    for part in target.split('/') {
        let is_inside = match part {
            "." => true,
            ".." => parts.pop().is_some(),
            // The start of an absolute path, too.
            "" => false,
            name => {
                parts.push(name);
                true
            }
        };
        if !is_inside {
            return Err("it is a link that leads out of the repository".to_owned());
        }
    }
    Ok(parts.join("/"))
}

/// One line of `git ls-tree -z`.
struct Entry<'a> {
    mode: &'a str,
    kind: &'a str,
    sha: &'a str,
    path: &'a str,
}

impl<'a> Entry<'a> {
    fn parse(line: &'a [u8]) -> Option<Self> {
        let line = std::str::from_utf8(line).ok()?;
        let (what, path) = line.split_once('\t')?;
        let mut what = what.split(' ');
        Some(Self {
            mode: what.next()?,
            kind: what.next()?,
            sha: what.next()?,
            path,
        })
    }
}

/// A `git cat-file` that hands out one file after another.
struct Blobs {
    child: std::process::Child,
    ask: Option<std::process::ChildStdin>,
    answers: BufReader<std::process::ChildStdout>,
    /// What of the last file, and of the line end after it, was not read.
    left: u64,
}

impl Blobs {
    fn start(mut command: Command) -> Result<Self, String> {
        let mut child = command
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| not_run(&error))?;
        let ask = child.stdin.take();
        let answers = child.stdout.take().ok_or("git has no output")?;
        Ok(Self {
            child,
            ask,
            answers: BufReader::new(answers),
            left: 0,
        })
    }

    fn open(&mut self, sha: &str) -> Result<Blob<'_>, String> {
        let gone = |error: std::io::Error| format!("git ended early: {error}");
        std::io::copy(
            &mut (&mut self.answers).take(self.left),
            &mut std::io::sink(),
        )
        .map_err(gone)?;
        let ask = self.ask.as_mut().ok_or("git takes no input")?;
        ask.write_all(format!("{sha}\n").as_bytes())
            .and_then(|()| ask.flush())
            .map_err(gone)?;
        let mut answer = String::new();
        (&mut self.answers)
            .take(200)
            .read_line(&mut answer)
            .map_err(gone)?;
        let mut answer = answer.trim_end().split(' ').skip(1);
        let length = match (answer.next(), answer.next()) {
            (Some("blob"), Some(length)) => length.parse().ok(),
            _ => None,
        };
        let length: u64 = length.ok_or_else(|| format!("the repository does not have {sha}"))?;
        self.left = length + 1;
        Ok(Blob {
            blobs: self,
            length,
        })
    }
}

impl Drop for Blobs {
    fn drop(&mut self) {
        // It ends when there is nothing more to ask, and a full pipe must not hold it up.
        self.ask.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Blob<'a> {
    blobs: &'a mut Blobs,
    length: u64,
}

impl Read for Blob<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        // The last byte is the line end after the content.
        let left = self.blobs.left.saturating_sub(1);
        let read = (&mut self.blobs.answers).take(left).read(buffer)?;
        self.blobs.left -= read as u64;
        Ok(read)
    }
}

/// `git`, unable to run a program for the repository or to ask the owner anything.
fn git(cwd: &Path, protocol: &str) -> Command {
    // One that a session's commands could have put on the way is passed over. Without another
    // the system's is named, and running it says that it is not there.
    let git = program::find("git", cwd).unwrap_or_else(|_| "/usr/bin/git".into());
    let mut command = Command::new(git);
    command.env("PATH", program::search_path(cwd));
    for (name, _) in std::env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    command
        .current_dir(cwd)
        .env_remove("SSH_ASKPASS")
        .env("GIT_ALLOW_PROTOCOL", protocol)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    for setting in [
        "core.askPass=",
        "core.hooksPath=/dev/null",
        "core.fsmonitor=false",
        "core.alternateRefsCommand=",
        "fetch.recurseSubmodules=false",
        "fetch.writeCommitGraph=false",
        "gc.auto=0",
        "maintenance.auto=false",
        // A server that stops sending does not hold this up for ever.
        "http.lowSpeedLimit=1000",
        "http.lowSpeedTime=60",
    ] {
        command.args(["-c", setting]);
    }
    command
}

fn not_run(error: &std::io::Error) -> String {
    format!("git could not be run: {error}")
}

fn run(command: Command) -> Result<String, String> {
    String::from_utf8(run_bytes(command)?).map_err(|_| "git answered with no text".to_owned())
}

/// `git` on the repository that is `dir` itself, with no way to the network.
pub(super) fn alone(dir: &Path) -> Command {
    let mut command = git(dir, "none");
    command.arg("--git-dir").arg(dir);
    command
}

/// The output of `command`, or the last thing it said when it failed.
pub(super) fn run_bytes(mut command: Command) -> Result<Vec<u8>, String> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| not_run(&error))?;
    let errors = child.stderr.take();
    // Read beside the output, because git stops when either pipe is full.
    let errors = std::thread::spawn(move || {
        let mut kept = Vec::new();
        if let Some(mut errors) = errors {
            let _ = (&mut errors).take(64 * 1024).read_to_end(&mut kept);
            let _ = std::io::copy(&mut errors, &mut std::io::sink());
        }
        kept
    });
    let mut bytes = Vec::new();
    let read = match child.stdout.take() {
        Some(output) => output.take(MAX_LIST_BYTES + 1).read_to_end(&mut bytes),
        None => Ok(0),
    };
    let too_long = bytes.len() as u64 > MAX_LIST_BYTES;
    if too_long || read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|error| not_run(&error))?;
    let errors = errors.join().unwrap_or_default();
    if too_long {
        return Err("it has too many files".to_owned());
    }
    if !status.success() {
        return Err(said(&errors));
    }
    Ok(bytes)
}

/// The line of git's errors that says the most, without a login that an address in it has.
fn said(errors: &[u8]) -> String {
    let text = String::from_utf8_lossy(errors);
    let lines = || text.lines().map(str::trim).filter(|line| !line.is_empty());
    let line = lines()
        .find(|line| line.starts_with("fatal:") || line.starts_with("error:"))
        .or_else(|| lines().next_back());
    let Some(line) = line else {
        return "git failed without a word".to_owned();
    };
    let line = line.split_once(": ").map_or(line, |(_, rest)| rest);
    let words = line.split(' ').map(|word| match word.split_once("://") {
        Some((scheme, rest)) => {
            let host = rest.split('/').next().unwrap_or_default();
            match host.rsplit_once('@') {
                Some((login, _)) => format!("{scheme}://{}", &rest[login.len() + 1..]),
                None => word.to_owned(),
            }
        }
        None => word.to_owned(),
    });
    let line = words.collect::<Vec<_>>().join(" ");
    line.chars().filter(|c| !c.is_control()).collect()
}

/// Whether git is there to run at all.
fn is_installed() -> bool {
    let mut version = Command::new(OsStr::new("git"));
    version.arg("--version").stdin(Stdio::null());
    version.stdout(Stdio::null()).stderr(Stdio::null());
    version.status().is_ok_and(|status| status.success())
}

/// Fail when it is not.
pub(super) fn check_installed() -> Result<(), PackageError> {
    match is_installed() {
        true => Ok(()),
        false => Err(PackageError::new(
            "git was not found, and it fetches Agent Plugins",
            "install git, or name a folder",
        )),
    }
}

/// A folder of this name for one install, that only the owner can open.
pub(super) fn scratch(path: &Path) -> Result<(), PackageError> {
    files::private_dir(path).map_err(|error| {
        PackageError::new(
            format!("{} could not be made: {error}", path.display()),
            "check the permissions of the servo home",
        )
    })
}

#[cfg(test)]
mod tests;
