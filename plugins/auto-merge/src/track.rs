//! What a session knows of its pull requests, and what is kept of it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use servo_agent_sdk::{
    GitHubHandle, GitHubReader, GitHubRepository, SessionCtx, SessionId, StayOpen, TurnId,
    TurnReason,
};
use tokio::sync::{Notify, watch};
use tokio::task::AbortHandle;

use crate::git::Store;
use crate::pull::{Place, Pull, Talk};
use crate::settings::{Config, Settings};

/// The file in the plugin's folder of the session.
const FILE: &str = "state.json";

/// Why a pull request that was followed waits after a start.
pub(crate) const RESTARTED: &str = "Servo was started again";

/// Something that a fix is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Cause {
    Conflict,
    Check {
        name: String,
    },
    Comment {
        /// What the model calls it, such as `c3`.
        id: String,
        /// Of the thread, the review, or the comment on GitHub.
        node: String,
        what: Said,
        by: String,
        /// Whether a person wrote in it.
        person: bool,
        /// Where it is, for one on a line.
        place: Option<String>,
        /// The last comment in it when it was handed over.
        last: String,
    },
}

/// What kind of comment one is, which decides what can be done with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Said {
    Thread,
    Review,
    Conversation,
}

impl Cause {
    /// What tells it from others on a pull request whose last commit is `head`.
    pub(crate) fn key(&self, head: &str) -> String {
        match self {
            Self::Conflict => format!("conflict:{head}"),
            Self::Check { name } => format!("check:{head}:{name}"),
            Self::Comment { last, .. } => format!("note:{last}"),
        }
    }

    /// Whether it is what an app wrote in the conversation. Many post a report after each
    /// push, so one goes along with a fix and is no reason for one.
    pub(crate) fn is_report(&self) -> bool {
        matches!(
            self,
            Self::Comment {
                what: Said::Conversation,
                person: false,
                ..
            }
        )
    }

    /// In words, such as `a failed check: macOS`.
    pub(crate) fn says(&self) -> String {
        match self {
            Self::Conflict => "a merge conflict".to_owned(),
            Self::Check { name } => format!("a failed check: {name}"),
            Self::Comment { by, place, .. } => match place {
                Some(place) => format!("a comment by @{by}: {place}"),
                None => format!("a comment by @{by}"),
            },
        }
    }
}

/// What the model was given for a commit whose checks still ran. Its fixes are held until
/// they are done.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Given {
    pub(crate) head: String,
    /// See [`Cause::key`].
    pub(crate) keys: BTreeSet<String>,
    /// Whether the checks are done, and the model was woken to push.
    #[serde(default)]
    pub(crate) asked: bool,
}

/// What Servo started one or more turns for, and what came of it with one push.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Fix {
    pub(crate) causes: Vec<Cause>,
    /// The first of its turns.
    pub(crate) turn: String,
    /// Each with its short ID and what its message says.
    pub(crate) commits: Vec<(String, String)>,
    /// What became of the comments, by the model's names for them.
    pub(crate) answers: BTreeMap<String, String>,
    pub(crate) over: bool,
}

/// A merge that the owner said yes to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Yes {
    pub(crate) head: String,
    pub(crate) base: String,
    /// When they were asked, or `None` when `auto` was their yes.
    pub(crate) asked_ms: Option<u64>,
}

/// A merge that GitHub was asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Merges {
    pub(crate) yes: Yes,
    pub(crate) method: String,
    /// What GitHub calls it. `None` once it waits in the merge queue.
    pub(crate) name: Option<String>,
}

/// A pull request that auto-merge is on for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Followed {
    pub(crate) number: u64,
    pub(crate) branch: String,
    pub(crate) settings: Settings,
    pub(crate) since_ms: u64,
    /// The commits that were its last one with Servo's knowledge.
    pub(crate) own: BTreeSet<String>,
    pub(crate) fixes: Vec<Fix>,
    /// How many of them count toward the limit.
    pub(crate) counted: u32,
    /// What those cost, in millionths of a dollar.
    pub(crate) cost: u64,
    /// How often each check was handed over since the owner last looked.
    pub(crate) tried: BTreeMap<String, u32>,
    /// Why it waits for the owner.
    pub(crate) paused: Option<String>,
    /// What the owner was told, so that they are told once.
    pub(crate) told: BTreeSet<String>,
    /// The last comment in each thread that is left as it is.
    pub(crate) left: BTreeMap<String, String>,
    /// The comments that were there at the start, or were handed over.
    pub(crate) seen: BTreeSet<String>,
    /// The comments that the owner handed over.
    pub(crate) handed: BTreeSet<String>,
    /// The people whose comments Servo settled and nobody has looked at since.
    pub(crate) settled: BTreeSet<String>,
    /// Who else pushed to it.
    pub(crate) others: BTreeSet<String>,
    /// The commits that may be pushed whatever is in them.
    pub(crate) allowed: BTreeSet<String>,
    /// What it was like when the owner said `Not yet`.
    pub(crate) put_off: Option<String>,
    /// The commit that GitHub refused to merge.
    pub(crate) refused: Option<String>,
    /// The commit that GitHub was asked to update.
    pub(crate) updating: Option<String>,
    pub(crate) yes: Option<Yes>,
    pub(crate) merges: Option<Merges>,
    /// The names of the checks of the commit before this one, and this one's.
    pub(crate) checks: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    pub(crate) given: Option<Given>,
}

impl Followed {
    pub(crate) fn new(pull: &Pull, settings: Settings) -> Self {
        Self {
            number: pull.number,
            branch: pull.branch.clone(),
            settings,
            since_ms: now_ms(),
            own: BTreeSet::from([pull.head.clone()]),
            fixes: Vec::new(),
            counted: 0,
            cost: 0,
            tried: BTreeMap::new(),
            paused: None,
            told: BTreeSet::new(),
            left: BTreeMap::new(),
            seen: BTreeSet::new(),
            handed: BTreeSet::new(),
            settled: BTreeSet::new(),
            others: BTreeSet::new(),
            allowed: BTreeSet::new(),
            put_off: None,
            refused: None,
            updating: None,
            yes: None,
            merges: None,
            checks: BTreeMap::new(),
            given: None,
        }
    }

    /// Start to count anew, since the owner has looked.
    pub(crate) fn go_on(&mut self) {
        self.paused = None;
        self.counted = 0;
        self.cost = 0;
        self.tried.clear();
        self.refused = None;
        self.put_off = None;
        self.updating = None;
        if let Some(given) = &mut self.given {
            // What is held stays so, and what still fails is handed over again.
            given.keys.clear();
            given.asked = false;
        }
    }

    /// What was given for `head`, if anything was while its checks ran.
    pub(crate) fn given_for(&self, head: &str) -> Option<&Given> {
        self.given.as_ref().filter(|given| given.head == head)
    }

    /// Whether the owner has not been told of `what` before.
    pub(crate) fn first(&mut self, what: impl Into<String>) -> bool {
        self.told.insert(what.into())
    }
}

/// What outlives the process.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Kept {
    /// The branches that the session worked on, the last one last.
    pub(crate) branches: Vec<String>,
    /// The pull requests that were found for them.
    pub(crate) numbers: BTreeSet<u64>,
    /// Whether it was looked for them once.
    pub(crate) looked: bool,
    pub(crate) followed: BTreeMap<u64, Followed>,
    /// How many comments were given a name.
    pub(crate) named: u64,
}

/// What the model said about a comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Fixed(Option<String>),
    Left(String),
}

/// The turn that prepares a pull request.
#[derive(Clone, Debug)]
pub(crate) struct Opening {
    pub(crate) turn: TurnId,
    pub(crate) settings: Settings,
    /// The number it got.
    pub(crate) opened: Option<u64>,
    /// Whether the command ran, which works once.
    pub(crate) tried: bool,
    /// Whether it ran and failed in a way that can be put right.
    pub(crate) failed: bool,
}

impl Opening {
    pub(crate) fn new(turn: TurnId, settings: Settings) -> Self {
        Self {
            turn,
            settings,
            opened: None,
            tried: false,
            failed: false,
        }
    }
}

/// A pull request that could not be opened in the turn for it, which the owner can have tried
/// again.
#[derive(Clone, Debug)]
pub(crate) struct Again {
    pub(crate) settings: Settings,
    /// Whether the owner wrote something that the turn that runs, or the next one, is for.
    pub(crate) written: bool,
    /// Whether the model knows.
    pub(crate) told: bool,
}

/// The fix that runs, or whose commits are being pushed.
#[derive(Clone, Debug)]
pub(crate) struct Running {
    pub(crate) number: u64,
    pub(crate) turn: TurnId,
    pub(crate) cost_before: Option<u64>,
    /// What its turns cost that are over, in millionths of a dollar.
    pub(crate) spent: u64,
    /// What the model pushed in its turn, each with its short ID and what its message says.
    pub(crate) pushed: Vec<(String, String)>,
    pub(crate) ended: Option<TurnReason>,
}

/// Something for the model with the owner's next message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fact {
    pub(crate) number: u64,
    /// What it is about. It is dropped when that is over, unless it is `None`.
    pub(crate) key: Option<String>,
    pub(crate) says: String,
}

/// What the owner answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Chose(usize),
    Declined,
    /// Nobody was there.
    Nobody,
}

/// A question that is up, or was answered.
#[derive(Debug)]
pub(crate) struct Question {
    pub(crate) number: u64,
    pub(crate) key: String,
    pub(crate) task: AbortHandle,
    pub(crate) answer: Option<Answer>,
    /// Whether it still is one, as of the last look.
    pub(crate) current: bool,
}

/// Everything about a session, but what never changes.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) kept: Kept,
    pub(crate) place: Option<Place>,
    pub(crate) repository: Option<GitHubRepository>,
    pub(crate) pulls: BTreeMap<u64, Pull>,
    pub(crate) talks: BTreeMap<u64, Talk>,
    pub(crate) running: Option<Running>,
    /// The fixes that wait for checks before they are pushed, while others can run.
    pub(crate) held: BTreeMap<u64, Running>,
    pub(crate) opening: Option<Opening>,
    pub(crate) again: Option<Again>,
    pub(crate) question: Option<Question>,
    pub(crate) facts: Vec<Fact>,
    pub(crate) marks: BTreeMap<String, Mark>,
    /// What the model calls each comment, with what it is.
    pub(crate) names: BTreeMap<String, (u64, Cause)>,
    /// Those whose branch may have commits that GitHub lacks.
    pub(crate) unpushed: BTreeSet<u64>,
    /// When something was last pushed to each.
    pub(crate) pushed: HashMap<u64, Instant>,
    /// The turn that runs.
    pub(crate) turn: Option<TurnId>,
    /// When a surface last showed the session.
    pub(crate) shown: Option<Instant>,
    /// When GitHub last answered, and since when it does not, with why.
    pub(crate) looked: Option<Instant>,
    pub(crate) problem: Option<(Instant, String)>,
    /// Whether to look without waiting.
    pub(crate) due: bool,
    pub(crate) store: Option<Store>,
    pub(crate) worker: Option<AbortHandle>,
    pub(crate) hold: Option<StayOpen>,
    /// Keeps other sessions from following the same.
    pub(crate) claims: BTreeMap<u64, File>,
    /// Who can write to the repository, as of when.
    pub(crate) writers: HashMap<String, (Instant, bool)>,
}

/// What does not depend on the session.
pub(crate) struct Hub {
    config: Mutex<Config>,
    github: Mutex<GitHubHandle>,
    track: Mutex<Option<Arc<Track>>>,
    pub(crate) gh: Option<PathBuf>,
    pub(crate) git: Option<PathBuf>,
}

/// Where a registration runs.
#[derive(Clone, Debug, Default)]
pub(crate) struct Around {
    pub(crate) trusted: bool,
    /// Where sessions say what they follow.
    pub(crate) claims: Option<PathBuf>,
}

impl Hub {
    pub(crate) fn new(gh: Option<PathBuf>, git: Option<PathBuf>) -> Self {
        Self {
            config: Mutex::default(),
            github: Mutex::default(),
            track: Mutex::default(),
            gh,
            git,
        }
    }

    /// Go by what was just registered.
    pub(crate) fn set_up(&self, config: Config, github: GitHubHandle) {
        *lock(&self.config) = config;
        *lock(&self.github) = github;
    }

    pub(crate) fn config(&self) -> Config {
        *lock(&self.config)
    }

    /// Start with `settings` from now on.
    pub(crate) fn choose(&self, settings: Settings) {
        lock(&self.config).defaults = Some(settings);
    }

    pub(crate) fn reader(&self) -> Option<Arc<dyn GitHubReader>> {
        lock(&self.github).reader()
    }

    /// What is known of the session of `ctx`, which was started by a person.
    pub(crate) fn track(self: &Arc<Self>, ctx: &SessionCtx, around: &Around) -> Arc<Track> {
        let mut track = lock(&self.track);
        if let Some(track) = track.as_ref().filter(|track| track.id == *ctx.session_id()) {
            return Arc::clone(track);
        }
        let fresh = Arc::new(Track::load(Arc::clone(self), ctx.clone(), around.clone()));
        *track = Some(Arc::clone(&fresh));
        fresh
    }

    /// The session that is known already.
    pub(crate) fn known(&self) -> Option<Arc<Track>> {
        lock(&self.track).clone()
    }

    /// Let go of the session, which is over.
    pub(crate) fn forget(&self) {
        let track = lock(&self.track).take();
        if let Some(track) = track {
            track.end();
        }
    }
}

/// A session and its pull requests.
pub(crate) struct Track {
    pub(crate) id: SessionId,
    pub(crate) hub: Arc<Hub>,
    pub(crate) ctx: SessionCtx,
    pub(crate) around: Around,
    state: Mutex<State>,
    pub(crate) wake: Notify,
    changed: watch::Sender<u64>,
}

impl Track {
    fn load(hub: Arc<Hub>, ctx: SessionCtx, around: Around) -> Self {
        let mut state = State::default();
        if let Some(home) = ctx.plugin_dir() {
            state.kept = read(&home.join(FILE)).unwrap_or_default();
        }
        for followed in state.kept.followed.values_mut() {
            if followed.paused.is_none() {
                followed.paused = Some(RESTARTED.to_owned());
                followed.told.remove(RESTARTED);
            }
        }
        Self {
            id: ctx.session_id().clone(),
            hub,
            ctx,
            around,
            state: Mutex::new(state),
            wake: Notify::new(),
            changed: watch::Sender::new(0),
        }
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Hears when something changed that a page shows.
    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Change what is known, keep what outlives the process, and have pages show it.
    pub(crate) fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let (kept, out) = {
            let mut state = self.state();
            let before = state.kept.clone();
            let out = change(&mut state);
            let follows = state.kept.followed.values().any(|one| one.paused.is_none());
            if follows != state.hold.is_some() {
                state.hold = follows.then(|| self.ctx.session()?.stay_open()).flatten();
            }
            ((state.kept != before).then(|| state.kept.clone()), out)
        };
        if let Some(kept) = kept
            && let Err(error) = self.keep(&kept)
        {
            self.ctx.warn(
                &format!("Auto-Merge couldn't write down what it follows: {error}"),
                "check the disk space and the permissions of the session's folder",
            );
        }
        self.changed.send_modify(|count| *count += 1);
        out
    }

    fn keep(&self, kept: &Kept) -> io::Result<()> {
        let home = self.home()?;
        let fresh = home.join(format!("{FILE}.tmp"));
        std::fs::write(&fresh, serde_json::to_vec(kept)?)?;
        std::fs::rename(fresh, home.join(FILE))
    }

    /// The plugin's folder of the session, which is there afterwards.
    pub(crate) fn home(&self) -> io::Result<PathBuf> {
        let home = self
            .ctx
            .plugin_dir()
            .ok_or_else(|| io::Error::other("the session is not stored"))?;
        std::fs::create_dir_all(&home)?;
        Ok(home)
    }

    /// Have it looked at GitHub now.
    pub(crate) fn hurry(&self) {
        self.state().due = true;
        self.wake.notify_one();
    }

    /// Claim the pull request for this session. Says which session has it when another does.
    pub(crate) fn claim(&self, repository: &GitHubRepository, number: u64) -> Result<(), String> {
        if self.state().claims.contains_key(&number) {
            return Ok(());
        }
        let Some(dir) = &self.around.claims else {
            return Ok(());
        };
        let GitHubRepository {
            host, owner, name, ..
        } = repository;
        let name = format!("{host}~{owner}~{name}~{number}").to_ascii_lowercase();
        let path = dir.join(name);
        let claimed = || -> io::Result<Result<File, String>> {
            std::fs::create_dir_all(dir)?;
            let file = File::options()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(&path)?;
            match file.try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => {
                    let by = std::fs::read_to_string(&path).unwrap_or_default();
                    return Ok(Err(by));
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
            }
            file.set_len(0)?;
            std::io::Write::write_all(&mut &file, self.id.to_string().as_bytes())?;
            Ok(Ok(file))
        };
        match claimed() {
            Ok(Ok(file)) => {
                self.state().claims.insert(number, file);
                Ok(())
            }
            Ok(Err(by)) => Err(format!(
                "Auto-Merge is on for #{number} in another session{}",
                match by.trim() {
                    "" => String::new(),
                    by => format!(", {}", crate::pull::line(by, 60)),
                }
            )),
            Err(error) => Err(format!("#{number} couldn't be claimed: {error}")),
        }
    }

    /// Say why something of the plugin cannot work here, if it cannot.
    pub(crate) async fn able(&self) -> Result<(Arc<dyn GitHubReader>, GitHubRepository), String> {
        if !self.around.trusted {
            return Err("Auto-Merge works only in a project that you trust".to_owned());
        }
        let reader = self.hub.reader();
        let reader = reader.ok_or("Auto-Merge needs the github plugin, which is off")?;
        let repository = reader.repository().await;
        let repository =
            repository.ok_or("Auto-Merge found no repository on GitHub for this project")?;
        self.state().repository = Some(repository.clone());
        Ok((reader, repository))
    }

    fn end(&self) {
        let mut state = self.state();
        for task in [
            state.worker.take(),
            state.question.take().map(|question| question.task),
        ]
        .into_iter()
        .flatten()
        {
            task.abort();
        }
        state.hold = None;
        state.claims.clear();
    }
}

fn read(path: &Path) -> Option<Kept> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Milliseconds since the Unix epoch.
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod tests;
