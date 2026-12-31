//! Moving commits between the project and GitHub.
//!
//! The session's commands can write in the project's repository, and git runs what is written
//! there: hooks, filters, helpers. So git runs in it only inside the sandbox and without a
//! login, and git with the owner's login only in a repository of Servo's own, which the sandbox
//! can't write. Commits cross over as bundles, which are data.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use servo_agent_sdk::helpers::git::HostGit;
use servo_agent_sdk::helpers::program;
use servo_agent_sdk::{
    FileAccess, FileRule, GitHubRepository, GitHubWriter, PathGlob, PermissionAccess,
    PermissionVerdict, SandboxPosture, SecretValue, SessionCtx, Signal, SpawnSpec, open_unlinked,
};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::Command;

use crate::track::now_ms;

/// Whether git may have to ask GitHub for what it does. A file's content is fetched only once
/// it is looked at, so also something that seems to stay here can have to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    Here,
    GitHub,
}

impl Reach {
    /// How long git may take.
    fn limit(self) -> Duration {
        Duration::from_secs(match self {
            Self::Here => 60,
            // A first time reads the whole history.
            Self::GitHub => 900,
        })
    }
}

/// The most that is read of what git prints, in bytes.
const PRINTED: usize = 32 * 1024 * 1024;

/// The remote of the own repository.
const REMOTE: &str = "github";

/// Something that git could not do, in words for the owner.
pub(crate) type Failed = String;

/// The commits of a branch that GitHub does not have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct New {
    /// The last of them.
    pub(crate) tip: String,
    /// Each with its short ID and the first line of its message, the last one first.
    pub(crate) commits: Vec<(String, String)>,
    /// The files they change, those of a merge only where it settles something.
    pub(crate) files: Vec<String>,
    /// What they add: messages, names, and lines. `None` when it is too much to look through.
    pub(crate) adds: Option<String>,
}

impl New {
    /// What to say before a merge when they change a file that decides what GitHub's checks do.
    pub(crate) fn changes_checks(&self) -> Option<String> {
        let files: Vec<&String> = self
            .files
            .iter()
            .filter(|file| file.starts_with(".github/"))
            .collect();
        match files.as_slice() {
            [] => None,
            [one] => Some(format!(
                "It changes {}, which decides what the checks do",
                crate::pull::line(one, 80)
            )),
            many => Some(format!(
                "It changes {} files in .github/, which decide what the checks do",
                many.len()
            )),
        }
    }

    pub(crate) fn has_lfs(&self) -> bool {
        let adds = self.adds.as_deref().unwrap_or_default();
        adds.contains("version https://git-lfs.github.com/spec/")
    }
}

/// How a repository names its objects. The two kinds can't be mixed, so the own repository
/// has to be as the project is, which is as GitHub's is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ObjectFormat {
    #[default]
    Sha1,
    Sha256,
}

impl ObjectFormat {
    /// Has git say it. One that doesn't know the question has only SHA-1.
    const ASK: [&str; 2] = ["rev-parse", "--show-object-format"];

    fn read(said: &str) -> Self {
        match said.trim() {
            "sha256" => Self::Sha256,
            _ => Self::Sha1,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
        }
    }

    /// How a bundle begins that git writes for such a repository without being asked for more.
    fn bundle(self) -> &'static [&'static str] {
        match self {
            Self::Sha1 => &["# v2 git bundle"],
            Self::Sha256 => &["# v3 git bundle", "@object-format=sha256"],
        }
    }
}

/// How the project's branch and GitHub's compare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Compared {
    /// GitHub has all that the project has.
    Same,
    /// GitHub has more.
    Behind,
    New(New),
    /// Each has commits that the other lacks. These are the project's.
    Apart(New),
    /// The project has no such branch.
    Gone,
}

/// The own repository of a session, and the way to GitHub from it.
#[derive(Clone)]
pub(crate) struct Store {
    /// The folder of the plugin in the session.
    home: PathBuf,
    format: ObjectFormat,
    url: String,
    /// The ways that git may take to reach the address.
    ways: &'static str,
    /// Whether the owner has no way of their own to start `ssh`.
    plain_ssh: bool,
    /// Servo's own sign-in, when that is used and not the owner's way to push.
    login: Option<Arc<dyn GitHubWriter>>,
}

/// The variable that git's helper reads the password from.
const PASSWORD: &str = "SERVO_GITHUB_PASSWORD";

/// The owner's own helpers are put aside for github.com, so that none keeps the password, and
/// this one answers. The password is in git's environment, which the sandbox closes to the
/// session's commands as it does the keychain.
const HELPERS: [&str; 2] = [
    "credential.https://github.com.helper=",
    "credential.https://github.com.helper=!f() { test \"$1\" = get && echo \
     username=x-access-token && echo \"password=$SERVO_GITHUB_PASSWORD\"; }; f",
];

impl Store {
    /// The repository in `home`, which is there already, for `repository` on GitHub, whose
    /// objects are named by `format`.
    pub(crate) async fn open(
        home: &Path,
        repository: &GitHubRepository,
        format: ObjectFormat,
        over_ssh: bool,
    ) -> Result<Self, Failed> {
        let GitHubRepository {
            host, owner, name, ..
        } = repository;
        let url = if over_ssh {
            format!("git@{host}:{owner}/{name}.git")
        } else {
            format!("https://{host}/{owner}/{name}.git")
        };
        Self::at(home, format, url, "https:ssh").await
    }

    /// The repository in `home`, for the one at `url`.
    pub(crate) async fn at(
        home: &Path,
        format: ObjectFormat,
        url: String,
        ways: &'static str,
    ) -> Result<Self, Failed> {
        let home = home.canonicalize().map_err(|error| error.to_string())?;
        let own = ["GIT_SSH", "GIT_SSH_COMMAND"];
        let mut store = Self {
            home,
            format,
            url,
            ways,
            plain_ssh: own.iter().all(|name| std::env::var_os(name).is_none()),
            login: None,
        };
        let dir = store.dir();
        let mut there = dir.join("HEAD").is_file();
        if there && ObjectFormat::read(&store.run(&ObjectFormat::ASK, Reach::Here).await?) != format
        {
            // It can never hold the project's commits. All it has came from GitHub or the project.
            std::fs::remove_dir_all(&dir).map_err(|error| error.to_string())?;
            there = false;
        }
        if !there {
            std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
            // Said either way, since the owner's settings can choose another one.
            let named = format!("--object-format={}", format.name());
            let init = ["init", "--quiet", "--bare", &named];
            store.run(&init, Reach::Here).await?;
        }
        for (key, value) in [
            ("url", store.url.as_str()),
            ("promisor", "true"),
            // Only what is looked at is fetched of a file.
            ("partialclonefilter", "blob:none"),
        ] {
            let key = format!("remote.{REMOTE}.{key}");
            store.run(&["config", &key, value], Reach::Here).await?;
        }
        let set = store.run(&["config", "--get", "core.sshCommand"], Reach::Here);
        store.plain_ssh &= set.await.is_err();
        Ok(store)
    }

    /// The same repository, which `login` reaches GitHub from if there is one.
    pub(crate) fn with_login(self, login: Option<Arc<dyn GitHubWriter>>) -> Self {
        Self { login, ..self }
    }

    /// Whether its address is one for Servo's own sign-in, or for the owner's way to push.
    pub(crate) fn is_for(&self, signed_in: bool) -> bool {
        self.login.is_some() == signed_in
    }

    fn dir(&self) -> PathBuf {
        self.home.join("repository")
    }

    /// Refuse to go on when a program or a file that git goes by is where the session's
    /// commands can write.
    pub(crate) async fn check(&self, posture: Option<&SandboxPosture>) -> Result<(), Failed> {
        let Some(posture) = posture.filter(|posture| posture.sandboxed) else {
            return Ok(());
        };
        let said = self.run(
            &["config", "--list", "--show-origin", "--null"],
            Reach::Here,
        );
        let said = said.await?;
        let own = ["git", "ssh"].map(|name| program::find(name, &self.home));
        let mut files: Vec<PathBuf> = own.into_iter().flatten().collect();
        let mut fields = said.split('\0');
        while let (Some(origin), Some(setting)) = (fields.next(), fields.next()) {
            if let Some(file) = origin.strip_prefix("file:") {
                files.push(self.dir().join(file));
            }
            let (key, value) = setting.split_once('\n').unwrap_or((setting, ""));
            let runs = matches!(key, "core.sshcommand" | "core.askpass" | "core.gitproxy")
                || (key.starts_with("credential.") && key.ends_with("helper"));
            if runs {
                files.extend(programs(key, value, &self.home));
            }
        }
        for file in files {
            if let Some(place) = is_writable(&file, posture) {
                return Err(format!(
                    "{} can be written by the session's commands, so nothing is pushed with \
                     your login",
                    place.display()
                ));
            }
        }
        Ok(())
    }

    /// Get what GitHub has of `branches`.
    pub(crate) async fn fetch(&self, branches: &[&str]) -> Result<(), Failed> {
        let refs: Vec<String> = branches
            .iter()
            .map(|branch| format!("+refs/heads/{branch}:{}", there(branch)))
            .collect();
        let mut args = vec![
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            REMOTE,
        ];
        args.extend(refs.iter().map(String::as_str));
        self.run(&args, Reach::GitHub).await.map(drop)
    }

    /// The commit that GitHub's `branch` ended with when it was fetched.
    pub(crate) async fn tip(&self, branch: &str) -> Result<String, Failed> {
        let named = format!("{}^{{commit}}", there(branch));
        let said = self
            .run(&["rev-parse", "--verify", "--quiet", &named], Reach::Here)
            .await?;
        Ok(said.trim().to_owned())
    }

    /// Whether `branch` is on GitHub now.
    pub(crate) async fn is_there(&self, branch: &str) -> Result<bool, Failed> {
        let named = format!("refs/heads/{branch}");
        let said = self
            .run(&["ls-remote", REMOTE, &named], Reach::GitHub)
            .await?;
        Ok(!said.trim().is_empty())
    }

    /// Take in what the project has of `branch` beyond `onto` and `base`, which were fetched.
    /// A branch that is not on GitHub has no `onto`.
    pub(crate) async fn compare(
        &self,
        ctx: &SessionCtx,
        branch: &str,
        onto: Option<&str>,
        base: &str,
    ) -> Result<Compared, Failed> {
        let exchange = Exchange::new(&self.home)?;
        let base = self.tip(base).await?;
        let known: Vec<&str> = onto.into_iter().chain([base.as_str()]).collect();
        let mut args = vec![branch];
        args.extend(&known);
        let said = exchange.run(ctx, OUT, &args).await?;
        let mut words = said.split_whitespace();
        let (tip, how) = match (words.next(), words.next()) {
            (Some("gone"), _) => return Ok(Compared::Gone),
            (Some(tip), Some(how)) if is_id(tip) => (tip.to_owned(), how),
            _ => return Err("the project's branch couldn't be read".to_owned()),
        };
        if Some(tip.as_str()) == onto {
            return Ok(Compared::Same);
        }
        if how == "bundle" {
            self.unpack(&exchange.dir, branch, &tip).await?;
        } else if !self.has(&tip).await {
            return Err("the project's commits couldn't be read".to_owned());
        }
        if let Some(onto) = onto {
            if self.is_within(&tip, onto).await {
                return Ok(Compared::Behind);
            }
            if !self.is_within(onto, &tip).await {
                return self.added(tip, &known).await.map(Compared::Apart);
            }
        } else if self.is_within(&tip, &base).await {
            return Ok(Compared::Same);
        }
        self.added(tip, &known).await.map(Compared::New)
    }

    /// Give the project the commits that GitHub has of `branches`, each as the ref that
    /// comes with it.
    pub(crate) async fn hand_in(
        &self,
        ctx: &SessionCtx,
        branches: &[(&str, &str)],
    ) -> Result<(), Failed> {
        let mut wanted = Vec::new();
        for (branch, name) in branches {
            wanted.push((there(branch), self.tip(branch).await?, *name));
        }
        let mut args: Vec<&str> = Vec::new();
        for (_, tip, name) in &wanted {
            args.extend([tip.as_str(), name]);
        }
        let asked = Exchange::new(&self.home)?;
        let said = asked.run(ctx, HAS, &args).await?;
        let missing: Vec<&str> = said
            .lines()
            .filter_map(|line| line.strip_prefix("no "))
            .collect();
        // A bundle has no name for a commit that is there already.
        wanted.retain(|(_, _, name)| missing.contains(name));
        if wanted.is_empty() {
            return Ok(());
        }
        // In a folder that no command in the sandbox could write before. Once one can, nothing
        // is written there from outside of it.
        let exchange = Exchange::new(&self.home)?;
        let file = exchange.dir.join("in");
        let file = file.to_string_lossy().into_owned();
        let mut args = vec!["bundle", "create", "--quiet", &file];
        args.extend(wanted.iter().map(|(there, ..)| there.as_str()));
        let mut known = Vec::new();
        for tip in said.lines().filter(|line| is_id(line)) {
            if self.has(tip).await {
                known.push(format!("^{tip}"));
            }
        }
        args.extend(known.iter().map(String::as_str));
        self.run(&args, Reach::GitHub).await?;
        let refs: Vec<String> = wanted
            .iter()
            .map(|(there, _, name)| format!("+{there}:{name}"))
            .collect();
        let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
        exchange.run(ctx, IN, &refs).await.map(drop)
    }

    /// Have GitHub's `branch` end with `tip`. It is refused when that would take a commit away.
    pub(crate) async fn push(&self, tip: &str, branch: &str) -> Result<(), Failed> {
        let to = format!("{tip}:refs/heads/{branch}");
        let args = ["push", "--quiet", "--no-verify", "--no-signed", REMOTE, &to];
        self.run(&args, Reach::GitHub).await.map(drop)
    }

    /// Whether `commit` is what a merge of `one` and `other` without a conflict comes to, and
    /// has both for its parents.
    pub(crate) async fn is_merge_of(&self, commit: &str, one: &str, other: &str) -> bool {
        let made = format!("{commit}^{{tree}}");
        let args = ["rev-list", "--parents", "--max-count=1", commit];
        let parents = self.run(&args, Reach::Here);
        let Ok(parents) = parents.await else {
            return false;
        };
        if parents.split_whitespace().skip(1).ne([one, other]) {
            return false;
        }
        let made = self
            .run(&["rev-parse", "--verify", &made], Reach::Here)
            .await;
        let merged = self
            .run(&["merge-tree", "--write-tree", one, other], Reach::GitHub)
            .await;
        matches!((made, merged), (Ok(made), Ok(merged))
            if merged.lines().next() == Some(made.trim()))
    }

    /// The files that a merge of `one` and `other` cannot settle by itself.
    pub(crate) async fn conflicts(&self, one: &str, other: &str) -> Vec<String> {
        let args = [
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            one,
            other,
        ];
        // It says so by failing, and prints them all the same.
        let printed = match self.ran(&args, Reach::GitHub).await {
            Ok((_, printed, _)) => printed,
            Err(_) => return Vec::new(),
        };
        printed.lines().skip(1).map(str::to_owned).collect()
    }

    /// Whether GitHub's `base` has commits that `tip` lacks, and that merge into it without a
    /// conflict.
    pub(crate) async fn lacks(&self, tip: &str, base: &str) -> Result<bool, Failed> {
        let base = self.tip(base).await?;
        Ok(!self.is_within(&base, tip).await && self.conflicts(tip, &base).await.is_empty())
    }

    /// The commits up to `tip` that are neither in `before` nor in `base`, all of which GitHub
    /// had when it was asked.
    pub(crate) async fn since(&self, tip: &str, before: &str, base: &str) -> Result<New, Failed> {
        let mut known = vec![base];
        // One that was replaced on GitHub may never have been here.
        if self.has(before).await {
            known.push(before);
        }
        self.added(tip.to_owned(), &known).await
    }

    /// What `branch` changes against `base`, as they are on GitHub.
    pub(crate) async fn changes(&self, branch: &str, base: &str) -> Result<String, Failed> {
        let between = format!("{}...{}", there(base), there(branch));
        self.run(
            &["diff", "--stat=100", "--no-ext-diff", &between],
            Reach::GitHub,
        )
        .await
    }

    async fn added(&self, tip: String, known: &[&str]) -> Result<New, Failed> {
        let mut not = vec!["--not"];
        not.extend(known);
        let log = |options: &[&'static str]| {
            let mut args = vec!["log"];
            args.extend(options);
            args.push(&tip);
            args.extend(&not);
            args.into_iter().map(str::to_owned).collect::<Vec<_>>()
        };
        let (commits, _) = worked(self.told(&log(&["--format=%h %s"])).await?)?;
        let (files, _) = worked(
            self.told(&log(&["--format=", "--name-only", "--cc", "-z"]))
                .await?,
        )?;
        let (patch, cut) = worked(
            self.told(&log(&[
                "--format=%n%an %ae%n%B",
                "--patch",
                "--cc",
                "--unified=0",
                "--text",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
            ]))
            .await?,
        )?;
        let mut files: Vec<String> = files
            .split('\0')
            .map(|file| file.trim_start_matches('\n').to_owned())
            .filter(|file| !file.is_empty())
            .collect();
        files.sort_unstable();
        files.dedup();
        Ok(New {
            commits: commits
                .lines()
                .filter_map(|line| line.split_once(' '))
                .map(|(id, says)| (id.to_owned(), crate::pull::line(says, 100)))
                .collect(),
            adds: (!cut).then(|| added(&patch, &files)),
            files,
            tip,
        })
    }

    /// Take the commits in the bundle `out` of the folder `exchange`, which has to end with
    /// `tip`. Anything can be there, a link too, since commands in the sandbox could write it.
    async fn unpack(&self, exchange: &Path, branch: &str, tip: &str) -> Result<(), Failed> {
        let broken = || "the project's commits couldn't be read".to_owned();
        let file = exchange.join("out");
        let file = file.strip_prefix(&self.home).map_err(|_| broken())?;
        let file = open_unlinked(&self.home, file).map_err(|_| broken())?;
        let mut file = BufReader::new(tokio::fs::File::from_std(file));
        let mut line = Vec::new();
        let mut names = false;
        let begins = self.format.bundle();
        for at in 0..1000 {
            line.clear();
            let mut limited = (&mut file).take(64 * 1024);
            let read = limited.read_until(b'\n', &mut line).await;
            read.map_err(|_| broken())?;
            let said = String::from_utf8_lossy(&line);
            let said = said.trim_end_matches('\n');
            match begins.get(at) {
                Some(begins) if said != *begins => return Err(broken()),
                Some(_) => {}
                // It asks for something that is not looked at here.
                None if said.starts_with('@') => return Err(broken()),
                None if said.is_empty() => break,
                None => names |= said == format!("{tip} refs/heads/{branch}"),
            }
        }
        if !names {
            return Err(broken());
        }
        // The bundle can hold a file as a difference to one that was never fetched.
        let args = ["index-pack", "--stdin", "--fix-thin", "--fsck-objects"];
        let mut child = self
            .command_for(&args, Reach::GitHub)
            .await?
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("git could not be started: {error}"))?;
        let mut input = child.stdin.take().ok_or_else(broken)?;
        let unpacked = tokio::time::timeout(Reach::GitHub.limit(), async {
            // One that stops reading says why with how it ends.
            let _ = tokio::io::copy(&mut file, &mut input).await;
            let _ = input.shutdown().await;
            drop(input);
            child.wait().await
        });
        match unpacked.await {
            Ok(Ok(ended)) if ended.success() && self.has(tip).await => Ok(()),
            _ => Err(broken()),
        }
    }

    async fn has(&self, commit: &str) -> bool {
        // Without asking GitHub for one that is missing.
        let named = format!("{commit}^{{commit}}");
        let Ok(mut asked) = self.command(&["cat-file", "-e", &named], Reach::Here) else {
            return false;
        };
        let asked = asked.stdout(Stdio::null()).stderr(Stdio::null()).status();
        matches!(tokio::time::timeout(Reach::Here.limit(), asked).await, Ok(Ok(ended)) if ended.success())
    }

    /// Whether `one` is `other` or comes before it.
    async fn is_within(&self, one: &str, other: &str) -> bool {
        let args = ["merge-base", "--is-ancestor", one, other];
        self.run(&args, Reach::Here).await.is_ok()
    }

    async fn run(&self, args: &[&str], reach: Reach) -> Result<String, Failed> {
        worked(self.ran(args, reach).await?).map(|(printed, _)| printed)
    }

    /// [`ran`](Self::ran) with what may have to be asked of GitHub.
    async fn told(&self, args: &[String]) -> Result<(Result<(), Failed>, String, bool), Failed> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.ran(&args, Reach::GitHub).await
    }

    /// Run git: how it ended with what it said of that, what it printed, and whether that was
    /// too much and is cut.
    async fn ran(
        &self,
        args: &[&str],
        reach: Reach,
    ) -> Result<(Result<(), Failed>, String, bool), Failed> {
        let mut child = self
            .command_for(args, reach)
            .await?
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("git could not be started: {error}"))?;
        let (out, errors) = (child.stdout.take(), child.stderr.take());
        let ended = tokio::time::timeout(reach.limit(), async {
            let (out, errors) = tokio::join!(read(out, PRINTED), read(errors, 64 * 1024));
            child.wait().await.map(|ended| (ended, out, errors))
        });
        let (ended, (out, cut), (errors, _)) = match ended.await {
            Ok(ended) => ended.map_err(|error| error.to_string())?,
            Err(_) => return Err("git took too long".to_owned()),
        };
        let printed = String::from_utf8_lossy(&out).into_owned();
        let how = if ended.success() {
            Ok(())
        } else {
            Err(why(&String::from_utf8_lossy(&errors)))
        };
        Ok((how, printed, cut))
    }

    /// Git, with Servo's own sign-in when it has one and may have to ask GitHub.
    async fn command_for(&self, args: &[&str], reach: Reach) -> Result<Command, Failed> {
        match (&self.login, reach) {
            (Some(login), Reach::GitHub) => {
                let password = login.password().await;
                self.signed(args, &password.map_err(|problem| problem.to_string())?)
            }
            // What stays on this machine needs no password.
            _ => self.command(args, reach),
        }
    }

    /// Git with `password` for github.com.
    fn signed(&self, args: &[&str], password: &SecretValue) -> Result<Command, Failed> {
        let settings = HELPERS.iter().flat_map(|helper| ["-c", helper]);
        let args: Vec<&str> = settings.chain(args.iter().copied()).collect();
        let mut command = self.command(&args, Reach::GitHub)?;
        command.env(PASSWORD, password.expose_secret());
        Ok(command)
    }

    fn command(&self, args: &[&str], reach: Reach) -> Result<Command, Failed> {
        let mut git = HostGit::at(&self.home);
        for setting in [
            "push.recurseSubmodules=no",
            "push.followTags=false",
            "color.ui=false",
            "core.quotePath=false",
        ] {
            git = git.with_setting(setting);
        }
        if reach == Reach::GitHub {
            git = git.with_network(self.ways);
        }
        let dir = self.dir();
        let own = [OsStr::new("--git-dir"), dir.as_os_str()];
        let command = git.command(own.into_iter().chain(args.iter().map(OsStr::new)));
        let mut command = Command::from(command.map_err(|missing| missing.to_string())?);
        command.kill_on_drop(true);
        if reach == Reach::GitHub {
            command.env_remove("GIT_NO_LAZY_FETCH");
            if self.plain_ssh
                && let Ok(ssh) = program::find("ssh", &self.home)
            {
                // Nobody may be there to type a password. The program by its whole path is the
                // one that was looked at.
                let ssh = ssh.to_string_lossy().replace('\'', r"'\''");
                command.env("GIT_SSH_COMMAND", format!("'{ssh}' -o BatchMode=yes"));
            }
        }
        Ok(command)
    }
}

/// What git printed, and whether that is cut, when it did what it was to do.
fn worked(ran: (Result<(), Failed>, String, bool)) -> Result<(String, bool), Failed> {
    let (how, printed, cut) = ran;
    how.map(|()| (printed, cut))
}

/// Where GitHub's `branch` is kept in the own repository.
fn there(branch: &str) -> String {
    format!("refs/github/{branch}")
}

fn is_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// What a patch adds, without the signs before each line, and the names of `files`.
fn added(patch: &str, files: &[String]) -> String {
    let mut adds = files.join("\n");
    let mut in_patch = false;
    for line in patch.lines() {
        if line.starts_with("diff --") {
            in_patch = true;
        } else if line.is_empty() {
            in_patch = false;
        }
        let kept = match line.strip_prefix('+') {
            _ if !in_patch => Some(line),
            Some(added) => Some(added.trim_start_matches(['+', ' '])),
            // A line that one side of a merge has too.
            None if line.starts_with(" +") => Some(&line[2..]),
            None => None,
        };
        if let Some(kept) = kept {
            adds.push('\n');
            adds.push_str(kept);
        }
    }
    adds
}

/// What git said about a failure, in one line.
fn why(errors: &str) -> String {
    let said = errors
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            line.strip_prefix("fatal: ")
                .or_else(|| line.strip_prefix("error: "))
                .or_else(|| line.strip_prefix("remote: "))
        })
        .find(|line| !line.is_empty())
        .or_else(|| errors.lines().map(str::trim).find(|line| !line.is_empty()));
    crate::pull::line(said.unwrap_or("git failed"), 200)
}

async fn read(from: Option<impl tokio::io::AsyncRead + Unpin>, most: usize) -> (Vec<u8>, bool) {
    let mut read = Vec::new();
    let Some(mut from) = from else {
        return (read, false);
    };
    let _ = (&mut from).take(most as u64).read_to_end(&mut read).await;
    let rest = tokio::io::copy(&mut from, &mut tokio::io::sink()).await;
    (read, rest.is_ok_and(|rest| rest > 0))
}

/// The programs that the value of a setting runs, as far as it names them. Git looks for them
/// where they are looked for here.
fn programs(key: &str, value: &str, home: &Path) -> Vec<PathBuf> {
    let (shell, line) = match value.strip_prefix('!') {
        Some(line) => (true, line),
        None => (!key.starts_with("credential."), value),
    };
    let first = line.trim_start();
    let first = match first.chars().next() {
        Some(quote @ ('"' | '\'')) => first[1..].split(quote).next(),
        _ => first.split_whitespace().next(),
    };
    let Some(first) = first.filter(|first| !first.is_empty()) else {
        return Vec::new();
    };
    if first.contains('/') {
        return vec![PathBuf::from(first)];
    }
    let name = if shell {
        first.to_owned()
    } else {
        format!("git-credential-{first}")
    };
    program::find(&name, home).into_iter().collect()
}

/// The file itself, or what it is a link to, when the session's commands can write it.
fn is_writable(file: &Path, posture: &SandboxPosture) -> Option<PathBuf> {
    let real = file.canonicalize().unwrap_or_else(|_| file.to_owned());
    let real_of = |path: &PathBuf| path.canonicalize().unwrap_or_else(|_| path.clone());
    let places: Vec<PathBuf> = posture
        .writable_paths
        .iter()
        .chain(posture.workspace.as_ref())
        .map(real_of)
        .collect();
    [file, real.as_path()]
        .into_iter()
        .find(|path| places.iter().any(|place| path.starts_with(place)))
        .map(Path::to_owned)
}

/// Writes the commits of branch `$1` that none of the others has to a bundle.
const OUT: &str = r#"
set -eu
tip=$(git rev-parse --verify --quiet "refs/heads/$1^{commit}") || { echo gone; exit 0; }
branch=$1; shift
not=()
for known; do
  if git cat-file -e "$known^{commit}" 2>/dev/null; then not+=("^$known"); fi
done
if [ "$(git rev-list --count "$tip" ${not[@]+"${not[@]}"} --)" = 0 ]; then echo "$tip known"; exit 0; fi
git bundle create --quiet "$EXCHANGE/out" "refs/heads/$branch" ${not[@]+"${not[@]}"}
echo "$tip bundle"
"#;

/// Names each commit as asked, and says which are missing, and then which others there are.
const HAS: &str = r#"
set -eu
all=yes
for ((at = 1; at < $#; at += 2)); do
  name=$((at + 1))
  if git cat-file -e "${!at}^{commit}" 2>/dev/null; then
    git update-ref "${!name}" "${!at}"
  else
    echo "no ${!name}"
    all=
  fi
done
if [ -n "$all" ]; then exit 0; fi
git for-each-ref --count=200 --sort=-committerdate --format='%(objectname)' refs/heads refs/remotes
"#;

const IN: &str = r#"
set -eu
git fetch --quiet --no-tags --no-write-fetch-head "$EXCHANGE/in" "$@"
"#;

/// Prints the start of the file `$1`.
const FILE: &str = r#"
set -eu
[ -f "$1" ] || { echo "$1 is not a file" >&2; exit 1; }
head -c 65536 -- "$1"
"#;

/// What the file at `path` says, as far as the session's commands can read it.
pub(crate) async fn read_file(
    ctx: &SessionCtx,
    home: &Path,
    path: &Path,
) -> Result<String, Failed> {
    let path = path.to_string_lossy();
    Exchange::new(home)?.run(ctx, FILE, &[&path]).await
}

/// Prints how the project names its objects.
const FORMAT: &str = "git rev-parse --show-object-format";

/// How the project names its objects. What it says only chooses between two kinds of repository.
pub(crate) async fn format_of(ctx: &SessionCtx, home: &Path) -> Result<ObjectFormat, Failed> {
    let said = Exchange::new(home)?.run(ctx, FORMAT, &[]).await?;
    Ok(ObjectFormat::read(&said))
}

/// The branch that the checkout around `cwd` is on.
pub(crate) fn branch_of(cwd: &Path) -> Option<String> {
    let dot = cwd
        .ancestors()
        .map(|dir| dir.join(".git"))
        .find(|dot| dot.exists())?;
    let dir = if dot.is_dir() {
        dot
    } else {
        // A worktree has a file there, which says where the rest is.
        let says = std::fs::read_to_string(&dot).ok()?;
        dot.parent()?
            .join(says.trim().strip_prefix("gitdir:")?.trim())
    };
    let head = std::fs::read_to_string(dir.join("HEAD")).ok()?;
    let branch = head.trim_end().strip_prefix("ref: refs/heads/")?;
    is_branch(branch).then(|| branch.to_owned())
}

/// Whether `name` can be the name of a branch and nothing else.
fn is_branch(name: &str) -> bool {
    let odd = |letter: char| letter.is_control() || " ~^:?*[\\".contains(letter);
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with(['-', '/', '.'])
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains(odd)
}

/// Prints the addresses of the project's remotes.
const REMOTES: &str = r"git config --get-regexp '^remote\..*\.(push)?url$' || true";

/// Whether the project reaches `repository` over SSH, as far as its remotes say. That only
/// chooses between two addresses that Servo makes itself.
pub(crate) async fn over_ssh(ctx: &SessionCtx, home: &Path, repository: &GitHubRepository) -> bool {
    let Ok(exchange) = Exchange::new(home) else {
        return false;
    };
    let said = exchange.run(ctx, REMOTES, &[]).await.unwrap_or_default();
    let of = repository.to_string().to_ascii_lowercase();
    said.lines().any(|line| {
        let url = line.split_whitespace().nth(1).unwrap_or_default();
        let url = url.to_ascii_lowercase();
        let named = url.strip_suffix(".git").unwrap_or(&url).ends_with(&of);
        named && (url.starts_with("git@") || url.starts_with("ssh://"))
    })
}

/// A folder that one command in the sandbox can write.
///
/// Its name is never used again: something that the command left running can still write
/// there.
struct Exchange {
    dir: PathBuf,
}

/// Counts the folders that this process made.
static MADE: AtomicU64 = AtomicU64::new(0);

impl Exchange {
    fn new(home: &Path) -> Result<Self, Failed> {
        let make = || -> io::Result<PathBuf> {
            let home = home.canonicalize()?.join("exchange");
            std::fs::create_dir_all(&home)?;
            let count = MADE.fetch_add(1, Ordering::Relaxed);
            let dir = home.join(format!("{}-{}-{count}", now_ms(), std::process::id()));
            // It fails for one that is there.
            std::fs::create_dir(&dir).map(|()| dir)
        };
        make()
            .map(|dir| Self { dir })
            .map_err(|error| format!("the session's folder can't be written: {error}"))
    }

    /// Run `script` with `args` in the project, where the session's commands run. Gives what it
    /// printed. What git has to say beside that comes apart, and only says why it failed.
    async fn run(&self, ctx: &SessionCtx, script: &str, args: &[&str]) -> Result<String, Failed> {
        let mut words = vec!["-c".to_owned(), script.to_owned(), "auto-merge".to_owned()];
        words.extend(args.iter().map(|arg| (*arg).to_owned()));
        let exchange = self.dir.to_string_lossy().into_owned();
        let env = vec![
            ("LC_ALL".to_owned(), "C".to_owned()),
            ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
            ("EXCHANGE".to_owned(), exchange),
        ];
        let own = FileRule::new(
            PathGlob::literal(&self.dir),
            PermissionAccess::Write,
            PermissionVerdict::Allow,
        );
        let spec = SpawnSpec::new("bash", ctx.cwd())
            .with_args(words)
            .with_env(env)
            .with_files(FileAccess::enforced(vec![own]))
            .with_own_state(Some(self.dir.clone()))
            .with_errors_apart(true);
        let mut child = ctx.spawn(spec).await.map_err(|error| error.to_string())?;
        let (output, errors) = (child.output(), child.errors());
        let ended = tokio::time::timeout(Reach::Here.limit(), async {
            let output = read(Some(output), 1024 * 1024);
            let (output, errors) = tokio::join!(output, read(errors, 64 * 1024));
            child.wait().await.map(|ended| (ended, output.0, errors.0))
        })
        .await;
        // With whatever git left running.
        let _ = child.signal_group(Signal::Kill);
        let Ok(ended) = ended else {
            let _ = child.wait().await;
            return Err("git took too long in the project".to_owned());
        };
        let (ended, printed, errors) = ended.map_err(|error| error.to_string())?;
        match ended.success() {
            true => Ok(String::from_utf8_lossy(&printed).into_owned()),
            false => Err(why(&String::from_utf8_lossy(&errors))),
        }
    }
}

impl Drop for Exchange {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests;
