//! What starts an automation besides a time: something that is asked again and again, and
//! answers with items.
//!
//! What a check found before is kept in a file of its own for each automation, because the
//! service reads the state every few seconds and this grows.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use servo_agent_sdk::{RunHost, RunItem, SessionId};

use crate::schedule::{duration, spelled};
use crate::state::{StateError, Store, Worked};

mod files;
mod git;
mod sessions;

/// How often a check is asked unless the file says otherwise, and at most.
const EVERY: Duration = Duration::from_secs(5 * 60);
const LEAST: Duration = Duration::from_secs(60);

/// The longest time between two. What the runs did meanwhile is not known for longer.
const MOST: Duration = Duration::from_secs(24 * 60 * 60);

/// The furthest off that the next check can be.
pub(crate) const AHEAD: SignedDuration = SignedDuration::from_hours(24);

/// How long after a check that has to wait a moment it is asked again.
const SOON: SignedDuration = SignedDuration::from_secs(10);

/// The most new items that one check takes. The rest are new again at the next one.
const TAKEN: usize = 20;

/// How long an automation may have been off for what it knew to count when it is on again.
const REMEMBERED: SignedDuration = SignedDuration::from_hours(24);

/// Something that is asked again and again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Check {
    pub(crate) every: Duration,
    pub(crate) source: Source,
}

/// What is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// Whether a branch has new commits.
    Git { branch: String },
    /// Whether files that match have changed.
    Files { paths: Vec<String> },
    /// Whether a session of the owner's has ended.
    Session,
}

impl Check {
    /// Read the check that the key `kind` with `value` asks for, or `None` when that is no
    /// check. `every` is what stands beside it.
    pub(crate) fn read(
        kind: &str,
        value: Value,
        every: Option<Value>,
    ) -> Option<Result<Self, String>> {
        let source = match kind {
            "git" => git::read(value),
            "files" => files::read(value),
            "session" => sessions::read(&value),
            _ => return None,
        };
        let every = match every {
            None => Ok(EVERY),
            Some(Value::String(text)) => match duration(&text) {
                Some(every) if (LEAST..=MOST).contains(&every) => Ok(every),
                Some(_) => Err(format!(
                    "every is {text}, and must be from 1m to 1d for a check"
                )),
                None => Err(format!(
                    "every is \"{text}\", which is not a time such as 5m or 1h"
                )),
            },
            Some(other) => Err(format!("every is {other}, and must be text, such as 5m")),
        };
        Some(source.and_then(|source| every.map(|every| Self { every, source })))
    }

    /// What it waits for, as a list says it.
    pub(crate) fn short(&self) -> String {
        match &self.source {
            Source::Git { branch } => format!("New commits on {branch}"),
            Source::Files { paths } => format!("When {} changes", paths.join(", ")),
            Source::Session => "When a session ends".to_owned(),
        }
    }

    /// The same as a sentence, with how often it is asked.
    pub(crate) fn words(&self) -> String {
        let every = spelled(self.every);
        format!("W{}. Looks every {every}", &self.when()[1..])
    }

    /// When it starts a run, in a sentence.
    pub(crate) fn when(&self) -> String {
        match &self.source {
            Source::Git { branch } => format!("when {branch} has new commits"),
            Source::Files { paths } => format!("when files change that match {}", paths.join(", ")),
            Source::Session => "when a session of yours in the folder ends".to_owned(),
        }
    }

    /// What tells it from the other checks of its automation. A change to what is asked makes
    /// it another one, of which nothing is known.
    fn key(&self) -> String {
        match &self.source {
            Source::Git { branch } => format!("git {branch}"),
            Source::Files { paths } => format!("files {}", paths.join("\n")),
            Source::Session => "session".to_owned(),
        }
    }

    async fn ask(&self, place: &Place<'_>, before: Option<&Known>) -> Result<Found, String> {
        match &self.source {
            Source::Git { branch } => git::ask(place, branch, before),
            Source::Files { paths } => files::ask(place, paths, before),
            Source::Session => sessions::ask(place, before).await,
        }
    }
}

/// Where and when a check is asked.
struct Place<'a> {
    cwd: &'a Path,
    host: &'a dyn RunHost,
    /// When runs of any automation worked, and where.
    worked: &'a [Worked],
    now: Timestamp,
    /// When it was asked before, if it was.
    before: Option<Timestamp>,
}

impl Place<'_> {
    /// The folders of runs that worked at `at`, or up to a minute before.
    fn worked_at(&self, at: Timestamp) -> impl Iterator<Item = &Worked> {
        self.worked.iter().filter(move |worked| worked.covers(at))
    }

    /// Whether what happened in the repository of the folder at `at` may be the work of a run.
    fn is_ours(&self, at: Timestamp) -> bool {
        self.worked_at(at).any(|worked| worked.is_at(self.cwd))
    }

    /// The same for a file that changed there.
    fn is_our_change(&self, at: Timestamp) -> bool {
        // A run with a worktree writes its files elsewhere.
        self.worked_at(at)
            .any(|worked| !worked.worktree && worked.is_at(self.cwd))
    }
}

/// What a check came to.
struct Found {
    items: Vec<RunItem>,
    /// What it left out because an automation did it, in words.
    passed: Vec<String>,
    /// What it knows now.
    known: Known,
    /// Whether it has to look again in a moment.
    unsettled: bool,
}

impl Found {
    fn nothing(known: Known) -> Self {
        Self {
            items: Vec::new(),
            passed: Vec::new(),
            known,
            unsettled: false,
        }
    }
}

/// What a check knows from the time before.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Known {
    /// The commit that the branch was at.
    Git(String),
    /// Each file that matched, with when it changed and how large it was.
    Files(BTreeMap<PathBuf, files::Stamp>),
    /// The sessions that were open.
    Sessions(Vec<SessionId>),
}

/// What is kept of one check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Memory {
    /// When it was last asked, and when it is asked next.
    at: Timestamp,
    next: Timestamp,
    known: Option<Known>,
}

/// What is kept of the checks of one automation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Memories {
    checks: BTreeMap<String, Memory>,
}

/// What all checks of an automation that were due came to.
pub(crate) struct Look {
    pub(crate) items: Vec<RunItem>,
    pub(crate) passed: Vec<String>,
    /// Why one could not be asked.
    pub(crate) problem: Option<String>,
    /// When the next of them is due.
    pub(crate) next: Option<Timestamp>,
    /// To be kept once the items are in line.
    pub(crate) memories: Memories,
}

/// Ask those of `checks` that are due `now`.
pub(crate) async fn look(
    checks: &[Check],
    cwd: &Path,
    host: &dyn RunHost,
    worked: &[Worked],
    before: Memories,
    now: Timestamp,
) -> Look {
    let mut look = Look {
        items: Vec::new(),
        passed: Vec::new(),
        problem: None,
        next: None,
        memories: Memories::default(),
    };
    for check in checks {
        let every = SignedDuration::try_from(check.every).unwrap_or(SignedDuration::MAX);
        let after = |time: SignedDuration| now.checked_add(time).unwrap_or(Timestamp::MAX);
        let key = check.key();
        let memory = before.checks.get(&key);
        // A time further off than one step is from before the clock was set back.
        let waits = memory.filter(|memory| now < memory.next && memory.next <= after(every));
        let memory = match waits {
            Some(memory) => memory.clone(),
            None => {
                let place = Place {
                    cwd,
                    host,
                    worked,
                    now,
                    before: memory.map(|memory| memory.at),
                };
                let known = memory.and_then(|memory| memory.known.as_ref());
                match check.ask(&place, known).await {
                    Ok(found) => {
                        look.items.extend(found.items);
                        look.passed.extend(found.passed);
                        // One that is unsettled has not taken anything in yet.
                        Memory {
                            at: match (found.unsettled, memory) {
                                (true, Some(memory)) => memory.at,
                                _ => now,
                            },
                            next: after(if found.unsettled { SOON } else { every }),
                            known: Some(found.known),
                        }
                    }
                    Err(why) => {
                        look.problem.get_or_insert(why);
                        Memory {
                            at: memory.map_or(now, |memory| memory.at),
                            next: after(every),
                            known: known.cloned(),
                        }
                    }
                }
            }
        };
        look.next = Some(look.next.map_or(memory.next, |next| next.min(memory.next)));
        look.memories.checks.insert(key, memory);
    }
    look
}

impl Store {
    fn memories_file(&self, name: &str) -> PathBuf {
        self.dir().join("checks").join(format!("{name}.json"))
    }

    /// What the checks of `name` know. What cannot be read is as good as nothing, and the next
    /// check is a first one.
    pub(crate) fn memories(&self, name: &str) -> Memories {
        let text = fs::read(self.memories_file(name)).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    pub(crate) fn remember(&self, name: &str, memories: &Memories) -> Result<(), StateError> {
        let text = serde_json::to_vec(memories).unwrap_or_default();
        self.write(&self.memories_file(name), &text)
    }

    pub(crate) fn forget(&self, name: &str) -> std::io::Result<()> {
        match fs::remove_file(self.memories_file(name)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Forget what the checks of `name` knew when that is from long before `now`, at which it
    /// is turned on.
    pub(crate) fn forget_old(&self, name: &str, now: Timestamp) -> std::io::Result<()> {
        let last = self.memories(name).checks.values().map(|m| m.at).max();
        match last.is_some_and(|last| now.duration_since(last) > REMEMBERED) {
            true => self.forget(name),
            false => Ok(()),
        }
    }
}

/// The only key of a check that takes one, which has to be `key`.
fn only(value: Value, key: &str, example: &str) -> Result<Value, String> {
    let mut map = match value {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    match (map.remove(key), map.keys().next()) {
        (Some(value), None) => Ok(value),
        (_, Some(other)) => Err(format!("{other} is not a setting there; write {example}")),
        (None, None) => Err(format!("it needs {key}; write {example}")),
    }
}

/// `count` things in words.
fn many(count: usize, one: &str, more: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        count => format!("{count} {more}"),
    }
}

/// `lines` as one text, of which a long list keeps the first.
fn listed(lines: &[String]) -> String {
    const MOST: usize = 50;
    let mut text = lines[..lines.len().min(MOST)].join("\n");
    if lines.len() > MOST {
        text.push_str(&format!("\nand {} more", lines.len() - MOST));
    }
    text
}

#[cfg(test)]
mod tests;
