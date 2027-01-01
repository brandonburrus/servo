//! What a run leaves in its folder, so that it can be shown when it is over and after a
//! restart.
//!
//! The folder is in the state of the plugin, which no command of the session can change.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::file::Workflow;
use crate::flows::read_copy;
use crate::live::Moment;
use crate::run::{Record, Run, State};
use crate::value::Value;
use servo_agent_plugin_sdk::SharedWorktree;
use servo_agent_plugin_sdk::helpers::files::{Replace, Sync};
use servo_agent_plugin_sdk::protocol::AgentWorktree;

/// Why a run ended that was cut off.
pub(crate) const EXITED: &str = "Servo exited";

const VERSION: u32 = 1;
const STATE: &str = "run.json";

/// A run as it is written down.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Stored {
    version: u32,
    pub(crate) number: u32,
    pub(crate) started_ms: u64,
    pub(crate) ended_ms: Option<u64>,
    inputs: BTreeMap<String, Value>,
    pub(crate) record: Record,
    /// What is told of each time that an agent or a command was started.
    pub(crate) steps: BTreeMap<usize, Told>,
    pub(crate) requests: u64,
    pub(crate) tokens: u64,
    pub(crate) cost_micros: Option<u64>,
    /// How long it has worked, without the time that it waited for its owner.
    #[serde(default)]
    pub(crate) worked_ms: u64,
    /// How long it was interrupted before, and since when it is now.
    #[serde(default)]
    pub(crate) paused_ms: u64,
    #[serde(default)]
    pub(crate) paused_at_ms: Option<u64>,
    /// Whether its read-only agents are only told not to write.
    #[serde(default)]
    pub(crate) only_told: bool,
    /// Which copy of the workflow it goes by, counted up by every change.
    #[serde(default)]
    pub(crate) copy: u32,
    /// After how many steps the session is told how the run stands, when it said so itself: 0
    /// for never.
    #[serde(default)]
    pub(crate) progress: Option<u32>,
    /// How many steps had ended when the session was last told anything.
    #[serde(default)]
    pub(crate) told_at: usize,
    /// Where the workflow was when the run started.
    #[serde(default)]
    pub(crate) from: Option<PathBuf>,
    /// The worktrees that are there, by the first step in each.
    #[serde(default)]
    pub(crate) trees: BTreeMap<usize, Tree>,
    /// The prepared folder of each copy that has one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) prepared: BTreeMap<PathBuf, PathBuf>,
    /// The end of what a `setup` printed that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) setup_said: Option<String>,
    /// What is told of those that stay after they were over.
    #[serde(default)]
    pub(crate) left: Vec<String>,
}

/// A worktree of a run.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Tree {
    pub(crate) worktree: AgentWorktree,
    /// The folder in it that stands for that of the session.
    pub(crate) dir: PathBuf,
}

impl From<SharedWorktree> for Tree {
    fn from(made: SharedWorktree) -> Self {
        Self {
            worktree: made.worktree,
            dir: made.dir,
        }
    }
}

/// One time that a step ran, beside what decides the order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Told {
    /// The agent, as the session calls it.
    pub(crate) agent: Option<String>,
    /// Whether it was started before, and cut off.
    #[serde(default)]
    pub(crate) is_again: bool,
    /// The copy of the workflow that it was started by.
    #[serde(default)]
    pub(crate) copy: u32,
    /// What the agent was told to do.
    pub(crate) task: Option<String>,
    /// The command line, with its values.
    pub(crate) line: Option<String>,
    /// The last message of the agent, or what the command printed.
    pub(crate) said: Option<String>,
    pub(crate) started_ms: u64,
    pub(crate) ended_ms: Option<u64>,
}

impl Told {
    pub(crate) fn now() -> Self {
        Self {
            started_ms: now_ms(),
            ..Self::default()
        }
    }
}

impl Stored {
    pub(crate) fn new(number: u32, run: &Run) -> Self {
        Self {
            version: VERSION,
            number,
            started_ms: now_ms(),
            ended_ms: None,
            inputs: run.inputs().clone(),
            record: run.record.clone(),
            steps: BTreeMap::new(),
            requests: 0,
            tokens: 0,
            cost_micros: None,
            worked_ms: 0,
            paused_ms: 0,
            paused_at_ms: None,
            only_told: false,
            copy: 0,
            progress: None,
            told_at: 0,
            from: None,
            trees: BTreeMap::new(),
            prepared: BTreeMap::new(),
            setup_said: None,
            left: Vec::new(),
        }
    }

    /// After how many steps the session is told how the run stands.
    pub(crate) fn told_every(&self, workflow: &Workflow) -> Option<u32> {
        self.progress
            .or(workflow.progress)
            .filter(|every| *every > 0)
    }

    /// Go on as `run`, by the copy with this number.
    pub(crate) fn goes_by(&mut self, run: &Run, copy: u32) {
        self.inputs = run.inputs().clone();
        self.record = run.record.clone();
        self.copy = copy;
    }

    /// How long the run has taken at `now`, without the time that it was interrupted.
    pub(crate) fn lasted_ms(&self, now: u64) -> u64 {
        let end = self.ended_ms.or(self.paused_at_ms).unwrap_or(now);
        end.saturating_sub(self.started_ms)
            .saturating_sub(self.paused_ms)
    }

    /// Say that it is interrupted from now on.
    pub(crate) fn pause(&mut self) {
        self.paused_at_ms.get_or_insert_with(now_ms);
    }

    /// Say that it goes on, or is over.
    pub(crate) fn unpause(&mut self) {
        if let Some(at) = self.paused_at_ms.take() {
            self.paused_ms += now_ms().saturating_sub(at);
        }
    }
}

/// The time, in milliseconds since the Unix epoch.
pub(crate) fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

/// Where the runs of a session are.
pub(crate) fn runs(state: &Path) -> PathBuf {
    state.join("runs")
}

/// A copy of the workflow in the folder of a run. A change makes another one, and what works
/// goes on by its own.
pub(crate) fn folder(run: &Path, copy: u32) -> PathBuf {
    match copy {
        0 => run.join("workflow"),
        copy => run.join(format!("workflow-{copy}")),
    }
}

/// The numbers of the runs in `runs`, the oldest first.
pub(crate) fn numbers(runs: &Path) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(runs) else {
        return Vec::new();
    };
    let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
    let mut numbers: Vec<u32> = names.filter_map(|name| name.parse().ok()).collect();
    numbers.sort_unstable();
    numbers
}

/// Make the folder of the next run.
pub(crate) fn next(runs: &Path) -> io::Result<(u32, PathBuf)> {
    fs::create_dir_all(runs)?;
    // Real, because the sandbox knows a folder by its real path.
    let runs = fs::canonicalize(runs)?;
    let mut number = numbers(&runs).last().map_or(1, |last| last + 1);
    loop {
        let dir = runs.join(number.to_string());
        match fs::create_dir(&dir) {
            Ok(()) => return Ok((number, dir)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error),
        }
    }
}

/// Write down how a run is, whole or not at all.
pub(crate) fn save(run: &Path, stored: &Stored) -> io::Result<()> {
    let text = serde_json::to_vec(stored)?;
    Replace::new(&run.join(STATE))
        .synced(Sync::BeforeLog)
        .write(&text)
}

/// Read a run that is not going. One that was, when it was written, has been interrupted since
/// Servo exited.
pub(crate) fn load(runs: &Path, number: u32) -> io::Result<Moment> {
    let dir = runs.join(number.to_string());
    let mut stored: Stored = serde_json::from_slice(&fs::read(dir.join(STATE))?)?;
    if stored.version != VERSION {
        return Err(io::Error::other("another version of Servo wrote it"));
    }
    let workflow = read_copy(&folder(&dir, stored.copy))?;
    let workflow = workflow.map_err(|_| io::Error::other("its workflow cannot be read"))?;
    let mut run = Run::restored(workflow, stored.inputs.clone(), stored.record.clone());
    if run.state().goes_on() {
        run.pause(State::Interrupted, EXITED);
        stored.record = run.record.clone();
        stored.pause();
        // Nobody wrote down when they were cut off.
        for told in stored.steps.values_mut() {
            told.ended_ms.get_or_insert(told.started_ms);
        }
    }
    Ok(Moment {
        run,
        stored,
        tails: BTreeMap::new(),
        is_live: false,
    })
}

/// The numbers of the runs in `runs` that were written down, the newest first. A start that was
/// cut off before its run began leaves a folder without a record, which is none.
fn written(runs: &Path) -> impl Iterator<Item = u32> {
    let is_written = move |number: &u32| runs.join(number.to_string()).join(STATE).exists();
    numbers(runs).into_iter().rev().filter(is_written)
}

/// The newest run in `runs` that can be read.
pub(crate) fn newest(runs: &Path) -> Option<Moment> {
    written(runs).find_map(|number| load(runs, number).ok())
}

/// Why the newest run in `runs` cannot be read, as a sentence, when it cannot.
pub(crate) fn unreadable(runs: &Path) -> Option<String> {
    let number = written(runs).next()?;
    let error = load(runs, number).err()?;
    Some(format!("run {number} cannot be read: {error}"))
}

/// Remove what starts have left in `runs` that were cut off before their run began. No other
/// start may be at work.
pub(crate) fn clear(runs: &Path) {
    for number in numbers(runs) {
        let dir = runs.join(number.to_string());
        if matches!(dir.join(STATE).try_exists(), Ok(false)) {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

/// The newest run in `runs`, when it is interrupted, and whether that is news: it was going
/// when Servo exited without a word. It is written down then, so it is news once.
pub(crate) fn interrupted(runs: &Path) -> Option<(Moment, bool)> {
    let number = written(runs).next()?;
    let dir = runs.join(number.to_string());
    let moment = load(runs, number).ok()?;
    if !moment.run.state().is_paused() {
        return None;
    }
    let before: Stored = serde_json::from_slice(&fs::read(dir.join(STATE)).ok()?).ok()?;
    let is_news = before.record.state.goes_on();
    if is_news {
        save(&dir, &moment.stored).ok()?;
    }
    Some((moment, is_news))
}

#[cfg(test)]
mod tests;
