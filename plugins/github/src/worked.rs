//! Which branches hold work of a session, so that its pull request is its own.
//!
//! The branch of a folder says nothing of who worked there: several sessions share a checkout,
//! and some only read. Git keeps a log of each branch, which says when it moved and how, so a
//! commit or a push that came while a command of the session ran is the session's.

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use servo_agent_sdk::{
    CallId, FaultPolicy, Registry, Result, SessionCtx, ToolAfterAnswer, ToolAfterHook,
    ToolAfterInput, ToolBeforeAnswer, ToolBeforeHook, ToolBeforeInput, TurnStartAnswer,
    TurnStartHook, TurnStartInput,
};

/// The file in the plugin's folder of the session.
const FILE: &str = "worked.json";
/// How many branches are kept, the last ones.
const MOST: usize = 50;
/// How much of a log's end is read.
const TAIL: u64 = 64 * 1024;
/// At most so long after the end of a command its hooks run.
const LATE: Duration = Duration::from_secs(1);
/// How many words of a command are looked at.
const WORDS: usize = 300;

/// The branches that the session with this folder of the plugin worked on, the last one last.
#[must_use]
pub fn worked_on(plugin_dir: &Path) -> Vec<String> {
    let kept = std::fs::read(plugin_dir.join(FILE)).ok();
    let kept = kept.and_then(|kept| serde_json::from_slice::<Kept>(&kept).ok());
    kept.unwrap_or_default().branches
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    branches: Vec<String>,
}

pub(crate) fn register(registry: &mut Registry) {
    let worked = Arc::new(Worked::default());
    let own = Arc::new(Own(Arc::clone(&worked)));
    registry.hook_turn_start(own.clone());
    registry.hook_tool_before(own.clone());
    registry.hook_tool_after(own);
    let below = Arc::new(Below(worked));
    registry.in_children(|registry| {
        registry.hook_tool_before(below.clone());
        registry.hook_tool_after(below);
    });
}

/// What is known while the session is open.
#[derive(Default)]
struct Worked {
    /// Where the session at the top keeps this.
    dir: Mutex<Option<PathBuf>>,
    /// The commands that run, each with when it was about to start.
    commands: Mutex<HashMap<CallId, (String, SystemTime)>>,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Worked {
    fn before(&self, input: ToolBeforeInput) {
        let ToolBeforeInput { call, .. } = input;
        let mut command = call.args.command;
        if let Some(dir) = call.args.dir {
            command = format!("{dir} {command}");
        }
        lock(&self.commands).insert(call.call_id, (command, SystemTime::now()));
    }

    fn after(&self, input: &ToolAfterInput, cwd: &Path) {
        let output = &input.output;
        let command = lock(&self.commands).remove(&output.call_id);
        let Some((command, asked)) = command else {
            return;
        };
        // It can have waited for the user before it ran, and some time went by since it ended.
        let took = Duration::from_millis(output.duration_ms) + LATE;
        let ran = SystemTime::now().checked_sub(took);
        let since = ran.map_or(asked, |ran| ran.max(asked));
        let Ok(since) = since.duration_since(UNIX_EPOCH) else {
            return;
        };
        let succeeded = output.exit_code == Some(0);
        let found = branches(cwd, &command, since.as_secs(), succeeded);
        // The folder is known once the session has one.
        let dir = lock(&self.dir);
        if let Some(dir) = dir.as_deref().filter(|_| !found.is_empty()) {
            // A session whose work can't be written down shows no pull request.
            let _ = keep(dir, &found);
        }
    }
}

/// Add `found` to what the plugin has in `dir`.
fn keep(dir: &Path, found: &BTreeSet<String>) -> std::io::Result<()> {
    let known = worked_on(dir);
    if known
        .last()
        .is_some_and(|last| found.len() == 1 && found.contains(last))
    {
        return Ok(());
    }
    let mut branches: Vec<String> = known;
    branches.retain(|branch| !found.contains(branch));
    branches.extend(found.iter().cloned());
    let over = branches.len().saturating_sub(MOST);
    branches.drain(..over);
    std::fs::create_dir_all(dir)?;
    let fresh = dir.join(format!("{FILE}.new"));
    File::create(&fresh)?.write_all(&serde_json::to_vec(&Kept { branches })?)?;
    std::fs::rename(fresh, dir.join(FILE))
}

/// The hooks of a session that a person started.
struct Own(Arc<Worked>);

impl Own {
    fn is_at(&self, ctx: &SessionCtx) {
        *lock(&self.0.dir) = ctx.plugin_dir();
    }
}

#[async_trait]
impl TurnStartHook for Own {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, _input: TurnStartInput, ctx: &SessionCtx) -> Result<TurnStartAnswer> {
        self.is_at(ctx);
        // Those that were refused have no end.
        lock(&self.0.commands).clear();
        Ok(TurnStartAnswer::Continue)
    }
}

#[async_trait]
impl ToolBeforeHook for Own {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: ToolBeforeInput, ctx: &SessionCtx) -> Result<ToolBeforeAnswer> {
        self.is_at(ctx);
        self.0.before(input);
        Ok(ToolBeforeAnswer::unchanged())
    }
}

#[async_trait]
impl ToolAfterHook for Own {
    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        self.0.after(&input, ctx.cwd());
        Ok(ToolAfterAnswer::Continue { patch: None })
    }
}

/// The hooks of its agents, whose work is the session's too.
struct Below(Arc<Worked>);

#[async_trait]
impl ToolBeforeHook for Below {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: ToolBeforeInput, _ctx: &SessionCtx) -> Result<ToolBeforeAnswer> {
        self.0.before(input);
        Ok(ToolBeforeAnswer::unchanged())
    }
}

#[async_trait]
impl ToolAfterHook for Below {
    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        self.0.after(&input, ctx.cwd());
        Ok(ToolAfterAnswer::Continue { patch: None })
    }
}

/// The branches that `command`, which ran in `cwd` from the second `since` until now, left a
/// commit or a push on, or opened a pull request for.
///
/// Another session can work in the same repository meanwhile. So only the branch of `cwd` is
/// looked at, and those that the command names, itself or by the folder of a worktree.
fn branches(cwd: &Path, command: &str, since: u64, succeeded: bool) -> BTreeSet<String> {
    let Some(here) = Checkout::around(cwd) else {
        return BTreeSet::new();
    };
    let ends = |letter: char| letter.is_whitespace() || "'\"`;:&|=()<>+".contains(letter);
    let words = command.split(ends).filter(|word| !word.is_empty());
    let words: BTreeSet<&str> = words.take(WORDS).collect();
    let there = words.iter().filter_map(|word| {
        let there = Checkout::at(&cwd.join(word))?;
        (there.common == here.common)
            .then_some(there.branch)
            .flatten()
    });
    let there: BTreeSet<String> = there.collect();
    // `gh` refuses to open a second one, so one that it opened is the session's.
    let opened = succeeded && command.contains("gh pr create");
    let mut found = BTreeSet::new();
    if opened {
        // The branch that it goes into can be named beside its own.
        let by_name = words.iter().filter(|word| here.has(word));
        if command.contains("--head") {
            found.extend(by_name.map(|word| (*word).to_owned()));
        }
        if found.is_empty() {
            found.extend(there.iter().cloned());
        }
        if found.is_empty() {
            found.extend(here.branch.clone());
        }
    }
    let named = words.into_iter().filter(|word| is_branch(word));
    let named = named.map(str::to_owned).chain(there);
    let moved = named
        .chain(here.branch.clone())
        .filter(|branch| here.was_worked_on(branch, since));
    found.extend(moved);
    found
}

/// A folder of a repository with files in it.
struct Checkout {
    /// Where the repository keeps what its worktrees share.
    common: PathBuf,
    /// None when it is on no branch.
    branch: Option<String>,
}

impl Checkout {
    fn around(cwd: &Path) -> Option<Self> {
        cwd.ancestors().find_map(Self::at)
    }

    fn at(dir: &Path) -> Option<Self> {
        let dot = dir.join(".git");
        let own = if dot.is_dir() {
            dot
        } else {
            // A worktree has a file there, which says where the rest is.
            let says = std::fs::read_to_string(&dot).ok()?;
            dir.join(says.trim().strip_prefix("gitdir:")?.trim())
        };
        let common = std::fs::read_to_string(own.join("commondir"));
        let common = common.map_or_else(|_| own.clone(), |at| own.join(at.trim()));
        let head = std::fs::read_to_string(own.join("HEAD")).ok()?;
        let branch = head.trim_end().strip_prefix("ref: refs/heads/");
        Some(Self {
            common: common.canonicalize().ok()?,
            branch: branch.filter(|name| is_branch(name)).map(str::to_owned),
        })
    }

    fn has(&self, branch: &str) -> bool {
        is_branch(branch) && self.common.join("logs/refs/heads").join(branch).is_file()
    }

    fn was_worked_on(&self, branch: &str, since: u64) -> bool {
        let logs = self.common.join("logs/refs");
        if moved(&logs.join("heads").join(branch), since, is_made) {
            return true;
        }
        let remotes = std::fs::read_dir(logs.join("remotes"))
            .into_iter()
            .flatten();
        let mut remotes = remotes.flatten().map(|remote| remote.path().join(branch));
        remotes.any(|log| moved(&log, since, |how| how == "update by push"))
    }
}

/// Whether the log at `path` has a move since the second `since` that `counts`, by how git
/// describes it.
fn moved(path: &Path, since: u64, counts: fn(&str) -> bool) -> bool {
    let tail = || -> std::io::Result<Vec<u8>> {
        let mut file = File::open(path)?;
        let from = file.metadata()?.len().saturating_sub(TAIL);
        file.seek(SeekFrom::Start(from))?;
        let mut tail = Vec::new();
        file.take(TAIL).read_to_end(&mut tail)?;
        Ok(tail)
    };
    let tail = tail().unwrap_or_default();
    let tail = String::from_utf8_lossy(&tail);
    let moves = tail.lines().filter_map(|line| {
        let (who, how) = line.split_once('\t')?;
        let at: u64 = who.rsplit(' ').nth(1)?.parse().ok()?;
        Some((at, how))
    });
    moves.rev().any(|(at, how)| at >= since && counts(how))
}

/// Whether a move of a branch that git describes as `how` left work on it. What a pull or a
/// fast-forward brings, and where a branch was made or set, is somebody else's.
fn is_made(how: &str) -> bool {
    let (what, more) = how.split_once(':').unwrap_or((how, ""));
    match what.split_whitespace().next().unwrap_or_default() {
        "commit" | "cherry-pick" | "revert" | "am" => true,
        "merge" => more.contains("Merge made by"),
        "rebase" => what.contains("finish"),
        _ => false,
    }
}

/// Whether `name` can be the name of a branch, and no way out of the folder of the logs.
fn is_branch(name: &str) -> bool {
    let odd = |letter: char| letter.is_control() || " ~^:?*[\\".contains(letter);
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('-')
        && !name.contains("@{")
        && !name.contains(odd)
        && Path::new(name)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

#[cfg(test)]
mod tests;
