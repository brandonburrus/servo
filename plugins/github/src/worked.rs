//! Which branches hold work of a session, so that its pull request is its own.
//!
//! The branch of a folder says nothing of who worked there: several sessions share a checkout,
//! and some only read. Git keeps a log of each branch, which says when it moved and how, so a
//! commit or a push that came while a command of the session ran is the session's.
//!
//! A pull request can be opened without git here, such as with a tool of an MCP server. So when
//! a command prints the address of one, GitHub is asked whether it was opened while the command
//! ran.

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::helpers::git::{Checkout, is_branch};
use servo_agent_plugin_sdk::{
    CallId, FaultPolicy, GitHubReader, Registry, Result, SessionCtx, ToolAfterAnswer,
    ToolAfterHook, ToolAfterInput, ToolBeforeAnswer, ToolBeforeHook, ToolBeforeInput,
    TurnStartAnswer, TurnStartHook, TurnStartInput,
};

/// The file in the plugin's folder of the session.
const FILE: &str = "worked.json";
/// How many branches are kept, the last ones.
const MOST: usize = 50;
/// The most of the file that is read.
const MOST_BYTES: u64 = 1024 * 1024;
/// How much of a log's end is read.
const TAIL: u64 = 64 * 1024;
/// At most so long after the end of a command its hooks run.
const LATE: Duration = Duration::from_secs(1);
/// How far GitHub's clock and the one here can be apart.
const CLOCKS: Duration = Duration::from_secs(10);
/// A command that names more pull requests than this lists them, and opened none.
const LISTED: usize = 3;
/// How many words of a command are looked at.
const WORDS: usize = 300;

/// The branches that the session with this folder of the plugin worked on, the last one last.
///
/// # Errors
///
/// What it wrote down cannot be read.
pub fn worked_on(plugin_dir: &Path) -> io::Result<Vec<String>> {
    let kept: Option<Kept> = files::read_json(&plugin_dir.join(FILE), MOST_BYTES)?;
    Ok(kept.unwrap_or_default().branches)
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    branches: Vec<String>,
}

/// `reader` says what GitHub has, where the project may ask it.
pub(crate) fn register(registry: &mut Registry, reader: Option<Arc<dyn GitHubReader>>) {
    let worked = Arc::new(Worked {
        reader,
        ..Worked::default()
    });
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

/// When a command ran: from, until.
type Span = (SystemTime, SystemTime);

/// What is known while the session is open.
#[derive(Default)]
struct Worked {
    /// Where the session at the top keeps this.
    dir: Mutex<Option<PathBuf>>,
    /// The commands that run, each with when it was about to start.
    commands: Mutex<HashMap<CallId, (String, SystemTime)>>,
    reader: Option<Arc<dyn GitHubReader>>,
    /// The pull requests that GitHub answered about.
    known: Mutex<BTreeSet<u64>>,
    /// Those that it did not answer about, each with when the commands ran that named it.
    unanswered: Mutex<HashMap<u64, Vec<Span>>>,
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

    fn after(self: &Arc<Self>, input: &ToolAfterInput, cwd: &Path) {
        let output = &input.output;
        let command = lock(&self.commands).remove(&output.call_id);
        let Some((command, asked)) = command else {
            return;
        };
        // It can have waited for the user before it ran, and some time went by since it ended.
        let took = Duration::from_millis(output.duration_ms) + LATE;
        let ran = SystemTime::now().checked_sub(took);
        let since = ran.map_or(asked, |ran| ran.max(asked));
        if self.reader.is_some() && output.text.contains("/pull/") {
            let (worked, text) = (Arc::clone(self), output.text.clone());
            let until = SystemTime::now();
            // The command's answer doesn't wait for GitHub.
            tokio::spawn(async move { worked.opened(&text, (since, until)).await });
        }
        let Ok(since) = since.duration_since(UNIX_EPOCH) else {
            return;
        };
        let succeeded = output.exit_code == Some(0);
        let found = branches(cwd, &command, since.as_secs(), succeeded);
        self.keep(&found);
    }

    fn keep(&self, found: &BTreeSet<String>) {
        // The folder is known once the session has one.
        let dir = lock(&self.dir);
        if let Some(dir) = dir.as_deref().filter(|_| !found.is_empty()) {
            // A session whose work can't be written down shows no pull request.
            let _ = keep(dir, found);
        }
    }

    /// Keep the branches of the pull requests that `text` names and that were opened while the
    /// command that printed it ran.
    async fn opened(&self, text: &str, ran: Span) {
        let Some(reader) = &self.reader else {
            return;
        };
        let Some(repository) = reader.repository().await else {
            return;
        };
        let named = repository.pulls_in(text);
        if named.len() > LISTED {
            return;
        }
        let mut found = BTreeSet::new();
        for number in named {
            if lock(&self.known).contains(&number) {
                continue;
            }
            let pull = reader.get(&format!("pulls/{number}")).await;
            let mut unanswered = lock(&self.unanswered);
            let Ok(pull) = pull else {
                // The next command that names it has it asked for again.
                unanswered.entry(number).or_default().push(ran);
                continue;
            };
            let mut spans = unanswered.remove(&number).unwrap_or_default();
            drop(unanswered);
            spans.push(ran);
            lock(&self.known).insert(number);
            found.extend(branch_opened(&pull, &repository.to_string(), &spans));
        }
        self.keep(&found);
    }
}

/// The branch of `pull`, as GitHub has it, when it is one of `repository` and the pull request
/// was opened in one of `spans`.
fn branch_opened(pull: &Value, repository: &str, spans: &[Span]) -> Option<String> {
    let at: jiff::Timestamp = pull["created_at"].as_str()?.parse().ok()?;
    let at = UNIX_EPOCH + Duration::from_secs(at.as_second().try_into().ok()?);
    let in_time = spans
        .iter()
        .any(|(since, until)| at + CLOCKS >= *since && at <= *until + CLOCKS);
    let home = pull["head"]["repo"]["full_name"].as_str()?;
    let branch = pull["head"]["ref"].as_str()?;
    (in_time && home.eq_ignore_ascii_case(repository) && is_branch(branch))
        .then(|| branch.to_owned())
}

/// Add `found` to what the plugin has in `dir`.
fn keep(dir: &Path, found: &BTreeSet<String>) -> io::Result<()> {
    let known = match worked_on(dir) {
        Ok(known) => known,
        Err(_) => {
            // It is moved out of the way and not written over.
            files::set_aside(&dir.join(FILE))?;
            Vec::new()
        }
    };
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
    files::private_dir(dir)?;
    files::replace(&dir.join(FILE), &serde_json::to_vec(&Kept { branches })?)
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
    let Ok(Some(here)) = Checkout::around(cwd) else {
        return BTreeSet::new();
    };
    let Ok(common) = here.common.canonicalize() else {
        return BTreeSet::new();
    };
    let ends = |letter: char| letter.is_whitespace() || "'\"`;:&|=()<>+".contains(letter);
    let words = command.split(ends).filter(|word| !word.is_empty());
    let words: BTreeSet<&str> = words.take(WORDS).collect();
    let there = words.iter().filter_map(|word| {
        let there = Checkout::at(&cwd.join(word)).ok()??;
        (there.common.canonicalize().ok()? == common)
            .then_some(there.branch)
            .flatten()
    });
    let there: BTreeSet<String> = there.collect();
    let logs = Logs {
        common: common.clone(),
    };
    // `gh` refuses to open a second one, so one that it opened is the session's.
    let opened = succeeded && command.contains("gh pr create");
    let mut found = BTreeSet::new();
    if opened {
        // The branch that it goes into can be named beside its own.
        let by_name = words.iter().filter(|word| logs.has(word));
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
        .filter(|branch| logs.was_worked_on(branch, since));
    found.extend(moved);
    found
}

/// The branches of the repository of a checkout, by the logs that git keeps of them.
struct Logs {
    /// Where the repository keeps what its worktrees share.
    common: PathBuf,
}

impl Logs {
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

#[cfg(test)]
mod tests;
