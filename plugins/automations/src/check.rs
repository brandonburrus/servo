//! What starts an automation besides a time: something that is asked again and again, and
//! answers with items.
//!
//! What a check found before is kept in a file of its own for each automation, because the
//! service reads the state every few seconds and this grows.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::helpers::files::read_json;
use servo_agent_plugin_sdk::{RunHost, RunItem, SessionId};

use self::github::Watch;
use self::script::{Script, Scripts};
use crate::schedule::{duration, spelled};
use crate::state::{Fix, StateError, Store, Worked};

mod files;
mod git;
pub(crate) mod github;
pub(crate) mod script;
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

/// How long after GitHub could not be asked with the owner's login it is asked again.
const LOGIN: SignedDuration = SignedDuration::from_hours(1);

/// The most new items that one check takes. The rest are new again at the next one.
const TAKEN: usize = 20;

/// More than what the checks of one automation know comes to.
const MEMORIES_MAX: u64 = 64 * 1024 * 1024;

/// How many times in a row a script may fail.
const FAILURES: u32 = 5;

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
    /// What happens in a repository on GitHub.
    GitHub(Watch),
    /// What a script prints.
    Script(Script),
}

impl Check {
    /// Read the check that the key `kind` with `value` asks for, or `None` when that is no
    /// check. `rest` is what stands beside it, for an owner whose home folder is `home`.
    pub(crate) fn read(
        kind: &str,
        value: Value,
        mut rest: Map<String, Value>,
        home: Option<&Path>,
    ) -> Option<Result<Self, String>> {
        let every = rest.remove("every");
        let source = match kind {
            "check" => script::read(&value, &mut rest, home),
            "git" => git::read(value),
            "github" => github::read(value),
            "files" => files::read(value),
            "session" => sessions::read(&value),
            _ => return None,
        };
        if let Some(key) = rest.keys().next().filter(|_| source.is_ok()) {
            return Some(Err(match script::BESIDE.contains(&key.as_str()) {
                true => format!("on: {key} is for check, and not for {kind}"),
                false => format!("on: {key} is not a setting of {kind}"),
            }));
        }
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
            Source::GitHub(watch) => watch.short(),
            Source::Script(script) => format!("When {} finds something", script.file),
        }
    }

    /// The same as a sentence, with how often it is asked.
    pub(crate) fn words(&self) -> String {
        let every = spelled(self.every);
        if let Source::Script(script) = &self.source {
            return format!("Runs {} every {every}", script.file);
        }
        format!("W{}. Looks every {every}", &self.when()[1..])
    }

    /// When it starts a run, in a sentence.
    pub(crate) fn when(&self) -> String {
        match &self.source {
            Source::Git { branch } => format!("when {branch} has new commits"),
            Source::Files { paths } => format!("when files change that match {}", paths.join(", ")),
            Source::Session => "when a session of yours in the folder ends".to_owned(),
            Source::GitHub(watch) => watch.when(),
            Source::Script(script) => format!("when {} finds something new", script.file),
        }
    }

    /// What tells it from the other checks of its automation. A change to what is asked makes
    /// it another one, of which nothing is known.
    fn key(&self) -> String {
        match &self.source {
            Source::Git { branch } => format!("git {branch}"),
            Source::Files { paths } => format!("files {}", paths.join("\n")),
            Source::Session => "session".to_owned(),
            Source::GitHub(watch) => watch.key(),
            // A change to the script does not make what it found new.
            Source::Script(script) => format!("check {}", script.file),
        }
    }

    pub(crate) fn script(&self) -> Option<&Script> {
        match &self.source {
            Source::Script(script) => Some(script),
            _ => None,
        }
    }

    pub(crate) fn github(&self) -> Option<&Watch> {
        match &self.source {
            Source::GitHub(watch) => Some(watch),
            _ => None,
        }
    }

    /// Whether what it finds can hold what a stranger wrote: anyone on GitHub, or whoever
    /// writes what a host answers.
    pub(crate) fn hears_strangers(&self) -> bool {
        match &self.source {
            Source::GitHub(watch) => watch.anyone,
            Source::Script(script) => !script.hosts.is_empty(),
            _ => false,
        }
    }

    /// What started a run for one of its items, in words that go on from "because of".
    fn trigger(&self) -> &'static str {
        match &self.source {
            Source::Git { .. } => "new commits on a branch",
            Source::Files { .. } => "files that changed",
            Source::Session => "the end of a session",
            Source::GitHub(watch) => watch.trigger(),
            Source::Script(_) => "something that a check script found",
        }
    }

    async fn ask(&self, place: &Place<'_>, before: Option<&Known>) -> Result<Found, Missed> {
        let found = match &self.source {
            Source::Git { branch } => git::ask(place, branch, before),
            Source::Files { paths } => files::ask(place, paths, before),
            Source::Session => sessions::ask(place, before).await,
            Source::GitHub(watch) => return github::ask(place, watch, before).await,
            Source::Script(script) => return script::ask(place, script, before).await,
        };
        found.map_err(Missed::Problem)
    }
}

/// Where a check is asked, and what is known for it.
#[derive(Clone, Copy)]
pub(crate) struct Around<'a> {
    /// The automation that it is a check of.
    pub(crate) name: &'a str,
    pub(crate) cwd: &'a Path,
    pub(crate) host: &'a dyn RunHost,
    pub(crate) scripts: &'a Scripts,
    /// The program that has the owner's login on GitHub.
    pub(crate) gh: Option<&'a Path>,
    /// When runs of any automation worked, and where.
    pub(crate) worked: &'a [Worked],
    pub(crate) now: Timestamp,
}

/// The same for one check, and when it is asked.
struct Place<'a> {
    name: &'a str,
    cwd: &'a Path,
    host: &'a dyn RunHost,
    /// The scripts of the automation, as they were approved.
    scripts: &'a Scripts,
    gh: Option<&'a Path>,
    /// Whether the owner only tries it.
    trial: bool,
    /// When runs of any automation worked, and where.
    worked: &'a [Worked],
    now: Timestamp,
    /// When it was asked before, if it was.
    before: Option<Timestamp>,
}

impl<'a> Place<'a> {
    fn new(around: Around<'a>, before: Option<Timestamp>, trial: bool) -> Self {
        let Around {
            name,
            cwd,
            host,
            scripts,
            gh,
            worked,
            now,
        } = around;
        Self {
            name,
            cwd,
            host,
            scripts,
            gh,
            trial,
            worked,
            now,
            before,
        }
    }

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
    /// What it found that is not new.
    seen: Vec<RunItem>,
    /// What it left out because an automation did it, in words.
    passed: Vec<String>,
    /// How many more that are not new were there, and were not read.
    unread: usize,
    /// The branches that some of the items are about, by the ID of the item.
    fixes: BTreeMap<String, Fix>,
    /// How the branches stand of the repository that it looked at.
    branches: Option<Branches>,
    /// What it knows now.
    known: Known,
    /// Whether it has to look again in a moment.
    unsettled: bool,
}

impl Found {
    fn nothing(known: Known) -> Self {
        Self {
            items: Vec::new(),
            seen: Vec::new(),
            passed: Vec::new(),
            unread: 0,
            fixes: BTreeMap::new(),
            branches: None,
            known,
            unsettled: false,
        }
    }
}

/// How the branches of a repository stand whose checks were looked at, each by its
/// [`Fix::key`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Branches {
    /// Such as `owner/name`.
    pub(crate) repository: String,
    /// Those whose checks have passed.
    pub(crate) passing: BTreeSet<String>,
    /// All there are, when all were seen.
    pub(crate) there: Option<BTreeSet<String>>,
}

/// Why a check came to nothing.
#[derive(Debug)]
enum Missed {
    /// It could not be asked.
    Problem(String),
    /// The owner's login on GitHub cannot be used, which they have to see to.
    Login(String),
    /// Its script failed, and the end of what that said.
    Failed { why: String, said: String },
    /// There is no network for its script.
    Offline,
    /// Its script or what runs it is not what was approved.
    Changed(String),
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
    /// What was there on GitHub.
    #[serde(rename = "github")]
    GitHub(github::Ids),
    /// The items that the script printed, the oldest first.
    Script(Vec<String>),
}

/// What is kept of one check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Memory {
    /// When it was last asked, and when it is asked next.
    at: Timestamp,
    next: Timestamp,
    known: Option<Known>,
    /// How the last one went.
    #[serde(default)]
    last: Last,
    /// How often it failed in a row.
    #[serde(default)]
    failures: u32,
}

/// How a check went, for the owner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Last {
    pub(crate) found: usize,
    pub(crate) new: usize,
    /// Whether it was the first, which starts nothing.
    pub(crate) first: bool,
    /// Why it came to nothing.
    pub(crate) problem: Option<String>,
}

impl Last {
    /// Why the owner's login on GitHub could not be used, in a few words.
    pub(crate) fn login(&self) -> Option<&str> {
        let why = self.problem.as_deref()?;
        why.starts_with(github::NO_LOGIN)
            .then(|| why.split(" to ").next().unwrap_or(why))
    }

    pub(crate) fn words(&self) -> String {
        if let Some(why) = &self.problem {
            return why.clone();
        }
        match (self.found, self.new) {
            (found, _) if self.first => {
                format!("found {found}. The first check starts nothing")
            }
            (0, _) => "found nothing".to_owned(),
            (1, 0) => "found 1, seen before".to_owned(),
            (2, 0) => "found 2, both seen before".to_owned(),
            (found, 0) => format!("found {found}, all seen before"),
            (found, new) => format!("found {found}, {new} new"),
        }
    }
}

/// What is kept of the checks of one automation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Memories {
    checks: BTreeMap<String, Memory>,
}

impl Memories {
    /// When the last check was, and how it went.
    pub(crate) fn last(&self) -> Option<(Timestamp, &Last)> {
        let last = self.checks.values().max_by_key(|memory| memory.at);
        last.map(|memory| (memory.at, &memory.last))
    }
}

/// Something new, which a run is to be about.
pub(crate) struct Thing {
    pub(crate) item: RunItem,
    /// What kind of thing it is, in words that go on from "because of".
    pub(crate) trigger: &'static str,
    /// The branch that is to be fixed.
    pub(crate) fix: Option<Fix>,
}

/// What all checks of an automation that were due came to.
pub(crate) struct Look {
    pub(crate) items: Vec<Thing>,
    pub(crate) passed: Vec<String>,
    pub(crate) branches: Vec<Branches>,
    /// Why one could not be asked.
    pub(crate) problem: Option<String>,
    /// Why the automation cannot go on.
    pub(crate) stop: Option<String>,
    /// When the next of them is due.
    pub(crate) next: Option<Timestamp>,
    /// To be kept once the items are in line.
    pub(crate) memories: Memories,
}

/// Ask those of `checks` that are due now.
pub(crate) async fn look(checks: &[Check], around: Around<'_>, before: Memories) -> Look {
    let mut look = Look {
        items: Vec::new(),
        passed: Vec::new(),
        branches: Vec::new(),
        problem: None,
        stop: None,
        next: None,
        memories: Memories::default(),
    };
    let now = around.now;
    for check in checks {
        let every = SignedDuration::try_from(check.every).unwrap_or(SignedDuration::MAX);
        let most = match check.github() {
            Some(_) => every.max(LOGIN),
            None => every,
        };
        let after = |time: SignedDuration| now.checked_add(time).unwrap_or(Timestamp::MAX);
        let key = check.key();
        let memory = before.checks.get(&key);
        // A time further off than one step is from before the clock was set back.
        let waits = memory.filter(|memory| now < memory.next && memory.next <= after(most));
        let memory = match waits {
            Some(memory) => memory.clone(),
            None => {
                let place = Place::new(around, memory.map(|memory| memory.at), false);
                let known = memory.and_then(|memory| memory.known.as_ref());
                let mut kept = Memory {
                    at: now,
                    next: after(every),
                    known: known.cloned(),
                    last: Last::default(),
                    failures: 0,
                };
                match check.ask(&place, known).await {
                    Ok(mut found) => {
                        kept.last.new = found.items.len();
                        kept.last.found = kept.last.new + found.seen.len() + found.unread;
                        kept.last.first = known.is_none();
                        kept.known = Some(found.known);
                        // One that is unsettled has not taken anything in yet.
                        if found.unsettled {
                            kept.at = memory.map_or(now, |memory| memory.at);
                            kept.next = after(SOON);
                        }
                        let mut fixes = std::mem::take(&mut found.fixes);
                        look.items.extend(found.items.into_iter().map(|item| Thing {
                            fix: fixes.remove(&item.id),
                            trigger: check.trigger(),
                            item,
                        }));
                        look.passed.extend(found.passed);
                        look.branches.extend(found.branches);
                    }
                    Err(missed) => {
                        kept.failures = memory.map_or(0, |memory| memory.failures);
                        // What happens until it works again is new to it then.
                        if check.script().is_none() {
                            kept.at = memory.map_or(now, |memory| memory.at);
                        }
                        kept.last.problem = Some(match missed {
                            Missed::Problem(why) => why,
                            Missed::Login(why) => {
                                kept.next = kept.next.max(after(LOGIN));
                                why
                            }
                            Missed::Offline => "there was no network".to_owned(),
                            Missed::Changed(why) => {
                                look.stop.get_or_insert(why.clone());
                                why
                            }
                            Missed::Failed { why, said } => {
                                kept.failures += 1;
                                let why = match said.lines().last() {
                                    Some(line) => format!("{why}: {}", line.trim()),
                                    None => why,
                                };
                                if kept.failures >= FAILURES {
                                    let why = format!("{why}. It failed {FAILURES} times in a row");
                                    look.stop.get_or_insert(why);
                                    // It gets as many again once it is turned on again.
                                    kept.failures = 0;
                                }
                                why
                            }
                        });
                    }
                }
                kept
            }
        };
        // A script may fail a few times before the owner hears of it.
        if check.script().is_none() && look.problem.is_none() {
            look.problem.clone_from(&memory.last.problem);
        }
        look.next = Some(look.next.map_or(memory.next, |next| next.min(memory.next)));
        look.memories.checks.insert(key, memory);
    }
    look
}

/// What one check found that the owner tries.
#[derive(Debug)]
pub(crate) struct Tried {
    pub(crate) new: Vec<RunItem>,
    pub(crate) seen: Vec<RunItem>,
    /// What it left out because an automation did it.
    pub(crate) passed: Vec<String>,
    /// Whether nothing is known from a check before.
    pub(crate) first: bool,
    /// Whether files change right now.
    pub(crate) unsettled: bool,
}

/// Why a check that the owner tries came to nothing, and the end of what its script said.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Untried {
    pub(crate) why: String,
    pub(crate) said: String,
    /// Whether only the login on GitHub is missing.
    pub(crate) login: bool,
}

/// Ask `check` once, with what is known from `before`, and keep nothing of it.
pub(crate) async fn try_out(
    check: &Check,
    around: Around<'_>,
    before: &Memories,
) -> Result<Tried, Untried> {
    let memory = before.checks.get(&check.key());
    let known = memory.and_then(|memory| memory.known.as_ref());
    let place = Place::new(around, memory.map(|memory| memory.at), true);
    let untried = |why: String, said: String| {
        Err(Untried {
            why,
            said,
            login: false,
        })
    };
    match check.ask(&place, known).await {
        Ok(found) => Ok(Tried {
            new: found.items,
            seen: found.seen,
            passed: found.passed,
            first: known.is_none(),
            unsettled: found.unsettled,
        }),
        Err(Missed::Login(why)) => Err(Untried {
            why,
            said: String::new(),
            login: true,
        }),
        Err(Missed::Problem(why) | Missed::Changed(why)) => untried(why, String::new()),
        Err(Missed::Failed { why, said }) => untried(why, said),
        Err(Missed::Offline) => untried("there is no network".to_owned(), String::new()),
    }
}

impl Store {
    fn memories_file(&self, name: &str) -> PathBuf {
        self.dir().join("checks").join(format!("{name}.json"))
    }

    /// What the checks of `name` know. A broken file is as good as none, and the next check is
    /// a first one.
    ///
    /// # Errors
    ///
    /// When the file is there and could not be read now, which is no reason to begin anew.
    pub(crate) fn memories(&self, name: &str) -> Result<Memories, StateError> {
        let path = self.memories_file(name);
        match read_json(&path, MEMORIES_MAX) {
            Ok(known) => Ok(known.unwrap_or_default()),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                Ok(Memories::default())
            }
            Err(error) => Err(StateError::Io(path, error)),
        }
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
        let known = self.memories(name).unwrap_or_default();
        let last = known.checks.values().map(|m| m.at).max();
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
