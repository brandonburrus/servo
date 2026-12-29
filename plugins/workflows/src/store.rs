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

use crate::file::parse;
use crate::folder::FILE;
use crate::live::Moment;
use crate::run::{Record, Run, State};
use crate::value::Value;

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
}

/// One time that a step ran, beside what decides the order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Told {
    /// The agent, as the session calls it.
    pub(crate) agent: Option<String>,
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

/// The copy of the workflow in the folder of a run.
pub(crate) fn folder(run: &Path) -> PathBuf {
    run.join("workflow")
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
    let new = run.join("run.json.new");
    fs::write(&new, text)?;
    fs::rename(new, run.join(STATE))
}

/// Read a run that is not going. One that was, when it was written, is over since Servo
/// exited.
pub(crate) fn load(runs: &Path, number: u32) -> io::Result<Moment> {
    let dir = runs.join(number.to_string());
    let mut stored: Stored = serde_json::from_slice(&fs::read(dir.join(STATE))?)?;
    if stored.version != VERSION {
        return Err(io::Error::other("another version of Servo wrote it"));
    }
    let text = fs::read_to_string(folder(&dir).join(FILE))?;
    let workflow = parse(&text).map_err(|_| io::Error::other("its workflow cannot be read"))?;
    let mut run = Run::restored(workflow, stored.inputs.clone(), stored.record.clone());
    if matches!(run.state(), State::Running | State::Blocked) {
        run.stop(EXITED);
        stored.record = run.record.clone();
    }
    Ok(Moment {
        run,
        stored,
        tails: BTreeMap::new(),
        is_live: false,
    })
}

/// Whether the newest run in `runs` was going when Servo exited. It is written down as over
/// then, so the answer is yes once.
pub(crate) fn was_cut_off(runs: &Path) -> Option<Moment> {
    let number = *numbers(runs).last()?;
    let dir = runs.join(number.to_string());
    let before: Stored = serde_json::from_slice(&fs::read(dir.join(STATE)).ok()?).ok()?;
    if !matches!(before.record.state, State::Running | State::Blocked) {
        return None;
    }
    let moment = load(runs, number).ok()?;
    save(&dir, &moment.stored).ok()?;
    Some(moment)
}

#[cfg(test)]
mod tests;
