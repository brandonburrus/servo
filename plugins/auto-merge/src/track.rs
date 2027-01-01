//! What a session knows of its pull requests, and what is kept of it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::{
    GitHubReader, GitHubRepository, ServiceHandle, SessionCtx, SessionId, StayOpen, TurnId,
};
use tokio::sync::{Notify, watch};
use tokio::task::AbortHandle;

use crate::git::Store;
use crate::pull::{Place, Pull, Talk};
use crate::settings::{Config, Merge, Settings};

/// The file in the plugin's folder of the session.
const FILE: &str = "state.json";
/// The most of that file that is read.
const MOST: u64 = 16 * 1024 * 1024;

/// How far the clock here and GitHub's can be apart, in milliseconds.
const CLOCKS: u64 = 60_000;

/// Why a pull request that was followed waits after a start.
pub(crate) const RESTARTED: &str = "Servo was started again";

/// Something new on a pull request, which the model is woken for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Cause {
    Conflict,
    Check {
        name: String,
        /// The run that failed. The same check can fail again when it is run again.
        #[serde(default)]
        job: Option<u64>,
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
    /// All checks are done, and the project has commits that GitHub lacks.
    Unpushed {
        tip: String,
        count: usize,
    },
    /// Nothing is in the way but commits of the base branch that it has to have first.
    Outdated,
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
            Self::Check { name, job } => {
                format!("check:{head}:{name}:{}", job.unwrap_or_default())
            }
            Self::Comment { last, .. } => format!("note:{last}"),
            Self::Unpushed { tip, .. } => format!("push:{tip}"),
            Self::Outdated => format!("outdated:{head}"),
        }
    }

    /// Whether it is what an app wrote in the conversation. Many post a report after each
    /// push, so one goes along with something else and wakes nobody.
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
            Self::Check { name, .. } => format!("a failed check: {name}"),
            Self::Comment { by, place, .. } => match place {
                Some(place) => format!("a comment by @{by}: {place}"),
                None => format!("a comment by @{by}"),
            },
            Self::Unpushed { .. } => "finished checks".to_owned(),
            Self::Outdated => "an outdated branch".to_owned(),
        }
    }
}

/// What reached GitHub with one push, and what the model was woken for before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Fix {
    pub(crate) causes: Vec<Cause>,
    /// The first turn that Servo started for it, or nothing when it was somebody else's.
    pub(crate) turn: String,
    /// Each with its short ID and what its message says.
    pub(crate) commits: Vec<(String, String)>,
    /// What became of the comments, by the model's names for them.
    pub(crate) answers: BTreeMap<String, String>,
    /// Whether it was pushed.
    pub(crate) over: bool,
}

impl Fix {
    /// Whether it was for comments alone, all of which have an answer.
    pub(crate) fn is_answered(&self) -> bool {
        self.causes.iter().all(|cause| match cause {
            Cause::Comment { id, .. } => self.answers.contains_key(id),
            _ => false,
        })
    }

    /// What it was for, in words.
    pub(crate) fn was_for(&self) -> String {
        let is_more = |cause: &&Cause| !matches!(cause, Cause::Unpushed { .. });
        let causes: Vec<String> = self
            .causes
            .iter()
            .filter(is_more)
            .map(Cause::says)
            .collect();
        match causes.is_empty() {
            true => "other changes".to_owned(),
            false => causes.join(", "),
        }
    }
}

/// A merge that the owner said yes to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Yes {
    pub(crate) head: String,
    pub(crate) base: String,
    /// When they were asked, or `None` when `auto` was their yes.
    pub(crate) asked_ms: Option<u64>,
    /// How it was to be merged when they said so.
    #[serde(default)]
    pub(crate) mode: Merge,
    /// What was not as usual about it then. Anything more is not covered.
    #[serde(default)]
    pub(crate) about: BTreeSet<String>,
}

impl Yes {
    /// Whether it still stands for merging `pull`, about which `now` is not as usual.
    pub(crate) fn holds(&self, pull: &Pull, mode: Merge, now: &[String]) -> bool {
        self.head == pull.head
            && self.base == pull.base
            && self.mode == mode
            && now.iter().all(|says| self.about.contains(says))
    }
}

/// How far a merge is that GitHub was asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub(crate) enum MergeStep {
    /// It was asked for, and there was no answer, for the reason that `why` has.
    Sent { since_ms: u64, why: String },
    /// GitHub works on it, under this name.
    Pending { name: String },
    /// It waits in the merge queue.
    Queued,
}

impl MergeStep {
    /// Just asked for.
    pub(crate) fn sent() -> Self {
        Self::Sent {
            since_ms: now_ms(),
            why: "there was no answer".to_owned(),
        }
    }
}

/// A merge that GitHub was asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Merges {
    pub(crate) yes: Yes,
    pub(crate) method: String,
    /// One that an older build wrote down has none.
    #[serde(default = "MergeStep::sent")]
    pub(crate) step: MergeStep,
}

/// A pull request that auto-merge is on for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Followed {
    pub(crate) number: u64,
    pub(crate) branch: String,
    pub(crate) settings: Settings,
    pub(crate) since_ms: u64,
    /// The commits that were its last one with Servo's knowledge.
    #[serde(default)]
    pub(crate) own: BTreeSet<String>,
    #[serde(default)]
    pub(crate) fixes: Vec<Fix>,
    /// How many pushes count toward the limit: those in turns that Servo started.
    #[serde(default)]
    pub(crate) counted: u32,
    /// What those turns cost, in millionths of a dollar.
    #[serde(default)]
    pub(crate) cost: u64,
    /// How often each check was handed over since the owner last looked.
    #[serde(default)]
    pub(crate) tried: BTreeMap<String, u32>,
    /// Why it waits for the owner.
    #[serde(default)]
    pub(crate) paused: Option<String>,
    /// What the owner was told, so that they are told once.
    #[serde(default)]
    pub(crate) told: BTreeSet<String>,
    /// The comments outside of threads that were there at the start, or were handed over.
    #[serde(default)]
    pub(crate) seen: BTreeSet<String>,
    /// The comments that the owner handed over.
    #[serde(default)]
    pub(crate) handed: BTreeSet<String>,
    /// The people whose comments the model took care of and nobody has looked at since.
    #[serde(default)]
    pub(crate) settled: BTreeSet<String>,
    /// Who else pushed to it.
    #[serde(default)]
    pub(crate) others: BTreeSet<String>,
    /// The commits that may be pushed whatever is in them.
    #[serde(default)]
    pub(crate) allowed: BTreeSet<String>,
    /// What it was like when the owner said `Not yet`.
    #[serde(default)]
    pub(crate) put_off: Option<String>,
    /// The commit that GitHub refused to merge.
    #[serde(default)]
    pub(crate) refused: Option<String>,
    #[serde(default)]
    pub(crate) yes: Option<Yes>,
    #[serde(default)]
    pub(crate) merges: Option<Merges>,
    /// The names of the checks of the commit before this one, and this one's.
    #[serde(default)]
    pub(crate) checks: BTreeMap<String, BTreeSet<String>>,
    /// What the model was told of, so that it is told once. See [`Cause::key`].
    #[serde(default)]
    pub(crate) told_model: BTreeSet<String>,
    /// Whether the model knows what its part is.
    #[serde(default)]
    pub(crate) briefed: bool,
    /// The last commit that Servo has looked at. Empty when a build before this one wrote it.
    #[serde(default)]
    pub(crate) last: String,
    /// What the owner should know of the pushed commits before they are merged.
    #[serde(default)]
    pub(crate) doubts: BTreeSet<String>,
    /// The checks that the model had run again, each with its commit.
    #[serde(default)]
    pub(crate) reran: BTreeSet<String>,
    /// Those that GitHub runs again only once the others are done, by name.
    #[serde(default)]
    pub(crate) to_rerun: BTreeMap<String, u64>,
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
            seen: BTreeSet::new(),
            handed: BTreeSet::new(),
            settled: BTreeSet::new(),
            others: BTreeSet::new(),
            allowed: BTreeSet::new(),
            put_off: None,
            refused: None,
            yes: None,
            merges: None,
            checks: BTreeMap::new(),
            told_model: BTreeSet::new(),
            briefed: false,
            last: pull.head.clone(),
            doubts: BTreeSet::new(),
            reran: BTreeSet::new(),
            to_rerun: BTreeMap::new(),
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
        self.yes = None;
        // What is still in the way is handed over again.
        self.told_model.clear();
    }

    /// The model hears of `causes`, on the commit `head`.
    pub(crate) fn hand(&mut self, causes: &[Cause], head: &str) {
        for cause in causes {
            self.told_model.insert(cause.key(head));
            match cause {
                Cause::Check { name, .. } => *self.tried.entry(name.clone()).or_default() += 1,
                Cause::Comment {
                    node,
                    what,
                    by,
                    person,
                    ..
                } if *what != Said::Thread => {
                    self.seen.insert(node.clone());
                    self.handed.remove(node);
                    // Nothing on GitHub says that it is still open.
                    if *person && *what == Said::Conversation {
                        self.settled.insert(by.clone());
                    }
                }
                _ => {}
            }
        }
        if let Some(fix) = self.fixes.last_mut().filter(|fix| !fix.over) {
            for cause in causes {
                if !fix.causes.contains(cause) {
                    fix.causes.push(cause.clone());
                }
            }
        }
    }

    /// `commits` are on GitHub now, the last one as `tip`.
    pub(crate) fn pushed(&mut self, tip: &str, commits: Vec<(String, String)>, counts: bool) {
        self.own.insert(tip.to_owned());
        tip.clone_into(&mut self.last);
        self.to_rerun.clear();
        if counts {
            self.counted += 1;
        }
        match self.fixes.last_mut().filter(|fix| !fix.over) {
            Some(fix) => {
                fix.commits = commits;
                fix.over = true;
            }
            None => self.fixes.push(Fix {
                causes: Vec::new(),
                turn: String::new(),
                commits,
                answers: BTreeMap::new(),
                over: true,
            }),
        }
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
    /// The repository that all of this is in, as `github.com/owner/name`.
    pub(crate) repository: Option<String>,
}

/// A pull request that the owner asked for and that is not open yet.
#[derive(Clone, Debug)]
pub(crate) struct Opening {
    /// The turn that Servo started for it.
    pub(crate) turn: TurnId,
    /// What auto-merge does for it, when the owner wants that.
    pub(crate) settings: Option<Settings>,
    pub(crate) draft: bool,
    pub(crate) since_ms: u64,
    /// The pull requests whose address a command printed since then. GitHub says which of them
    /// is new and the owner's.
    pub(crate) named: BTreeSet<u64>,
    /// Those that were opened since then in another way than with `auto-merge open`.
    pub(crate) found: BTreeSet<u64>,
    /// Whether its turn is over and nobody has looked for a pull request since.
    pub(crate) over: bool,
}

impl Opening {
    pub(crate) fn new(turn: TurnId, settings: Option<Settings>, draft: bool) -> Self {
        Self {
            turn,
            settings,
            draft,
            since_ms: now_ms(),
            named: BTreeSet::new(),
            found: BTreeSet::new(),
            over: false,
        }
    }

    /// Whether `pull` can be the one that was asked for: opened since then, by the `owner`.
    pub(crate) fn is_new(&self, pull: &Pull, owner: &str) -> bool {
        let since = self.since_ms.saturating_sub(CLOCKS);
        pull.is_open() && pull.by == owner && pull.opened_ms.is_some_and(|at| at >= since)
    }
}

/// The turn that Servo started for a pull request, while it runs.
#[derive(Clone, Debug)]
pub(crate) struct Running {
    pub(crate) number: u64,
    pub(crate) turn: TurnId,
    pub(crate) cost_before: Option<u64>,
    /// Whether something went to GitHub in it.
    pub(crate) did: bool,
}

/// Something that was posted and that the owner has not been told of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Posted {
    pub(crate) number: u64,
    /// Whose comment it was about, if it was not the owner's own.
    pub(crate) by: Option<String>,
    pub(crate) replied: bool,
    pub(crate) resolved: bool,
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
    pub(crate) opening: Option<Opening>,
    pub(crate) question: Option<Question>,
    pub(crate) facts: Vec<Fact>,
    /// What the model calls each comment, with what it is.
    pub(crate) names: BTreeMap<String, (u64, Cause)>,
    /// The open comments of each, as of the last look.
    pub(crate) open: BTreeMap<u64, Vec<Cause>>,
    /// The new comments of each, and since when there was no other.
    pub(crate) quiet: BTreeMap<u64, (BTreeSet<String>, Instant)>,
    /// What the model read a line about in a turn of the owner's, which may be about something
    /// else.
    pub(crate) mentioned: BTreeSet<String>,
    pub(crate) posted: Vec<Posted>,
    /// Those whose branch may have commits that GitHub lacks, and whether the model is woken
    /// for them. It is not for what it commits in a turn of the owner's.
    pub(crate) unpushed: BTreeMap<u64, bool>,
    /// How many such commits each has that nobody is woken for any more.
    pub(crate) left_here: BTreeMap<u64, usize>,
    /// When something was last pushed to each.
    pub(crate) pushed: HashMap<u64, Instant>,
    /// The turn that runs.
    pub(crate) turn: Option<TurnId>,
    /// Whether that turn is the owner's: it began with a message of theirs, or got one.
    pub(crate) owners: bool,
    /// Whether the owner wrote a message that begins the next turn.
    pub(crate) wrote: bool,
    /// When a surface last showed the session.
    pub(crate) shown: Option<Instant>,
    /// When GitHub last answered, and since when it does not, with why.
    pub(crate) looked: Option<Instant>,
    pub(crate) problem: Option<(Instant, String)>,
    /// Why the plugin can't work in this project, as of the last time an app asked.
    pub(crate) unable: Option<String>,
    /// Whether what is followed is in another repository than the project is now.
    pub(crate) elsewhere: bool,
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

impl State {
    /// The pull request that Servo started the turn for that runs.
    pub(crate) fn woken_for(&self) -> Option<u64> {
        let running = self.running.as_ref()?;
        (self.turn.as_ref() == Some(&running.turn)).then_some(running.number)
    }
}

/// What does not depend on the session.
#[derive(Default)]
pub(crate) struct Hub {
    config: Mutex<Config>,
    github: Mutex<ServiceHandle<dyn GitHubReader>>,
    track: Mutex<Option<Arc<Track>>>,
}

/// Where a registration runs.
#[derive(Clone, Debug, Default)]
pub(crate) struct Around {
    pub(crate) trusted: bool,
    /// Where sessions say what they follow.
    pub(crate) claims: Option<PathBuf>,
}

impl Hub {
    /// Go by what was just registered.
    pub(crate) fn set_up(&self, config: Config, github: ServiceHandle<dyn GitHubReader>) {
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
        lock(&self.github).get()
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
    /// Held while the state is written, so that the last change is what stays. `true` while a
    /// file is in the way that can't be read and can't be moved.
    keeping: Mutex<bool>,
    pub(crate) wake: Notify,
    changed: watch::Sender<u64>,
}

impl Track {
    fn load(hub: Arc<Hub>, ctx: SessionCtx, around: Around) -> Self {
        let mut state = State::default();
        let mut stuck = false;
        if let Some(home) = ctx.plugin_dir() {
            (state.kept, stuck) = read_or_move(&ctx, &home.join(FILE));
        }
        for followed in state.kept.followed.values_mut() {
            // Whoever continues says what is to be merged.
            followed.yes = None;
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
            keeping: Mutex::new(stuck),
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
        let (changed, out) = {
            let mut state = self.state();
            let before = state.kept.clone();
            let out = change(&mut state);
            let follows = state.kept.followed.values().any(|one| one.paused.is_none());
            // One that was just opened is still to be found.
            let holds = follows || state.opening.as_ref().is_some_and(|opening| opening.over);
            if holds != state.hold.is_some() {
                state.hold = holds.then(|| self.ctx.session()?.stay_open()).flatten();
            }
            (state.kept != before, out)
        };
        if changed && let Err(error) = self.keep() {
            self.ctx.warn(
                &format!("Auto-Merge couldn't write down what it follows: {error}"),
                "check the disk space and the permissions of the session's folder",
            );
        }
        self.changed.send_modify(|count| *count += 1);
        out
    }

    fn keep(&self) -> io::Result<()> {
        let mut stuck = lock(&self.keeping);
        // Read under the lock: another change may have come in between.
        let kept = serde_json::to_vec(&self.state().kept)?;
        let file = self.home()?.join(FILE);
        if *stuck {
            files::set_aside(&file)?;
            *stuck = false;
        }
        files::replace(&file, &kept)
    }

    /// The plugin's folder of the session, which is there afterwards.
    pub(crate) fn home(&self) -> io::Result<PathBuf> {
        let home = self
            .ctx
            .plugin_dir()
            .ok_or_else(|| io::Error::other("the session is not stored"))?;
        files::private_dir(&home)?;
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
        let before = self.moved(&repository);
        self.state().elsewhere = before.is_some();
        if let Some(before) = before {
            return Err(format!(
                "it is on for pull requests of {before}, and the project's repository is now {}. \
                 /auto-merge stop turns it off for them",
                name_of(&repository)
            ));
        }
        self.state().repository = Some(repository.clone());
        Ok((reader, repository))
    }

    /// The repository of what is followed, when that is not `now`. While nothing is followed,
    /// what is known of the one before is dropped.
    fn moved(&self, now: &GitHubRepository) -> Option<String> {
        let name = name_of(now);
        let same = |state: &State| state.kept.repository.as_ref() == Some(&name);
        if same(&self.state()) {
            return None;
        }
        self.update(|state| {
            if let Some(before) = &state.kept.repository {
                if !state.kept.followed.is_empty() {
                    return Some(before.clone());
                }
                state.kept.numbers.clear();
                state.kept.looked = false;
                state.pulls.clear();
                state.talks.clear();
                state.place = None;
            }
            state.kept.repository = Some(name);
            None
        })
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

fn name_of(repository: &GitHubRepository) -> String {
    let GitHubRepository {
        host, owner, name, ..
    } = repository;
    format!("{host}/{owner}/{name}").to_ascii_lowercase()
}

fn read(path: &Path) -> io::Result<Option<Kept>> {
    files::read_json(path, MOST)
}

/// What the file at `path` holds. One that cannot be read is moved aside and the owner is told.
/// `true` when it could not be moved.
fn read_or_move(ctx: &SessionCtx, path: &Path) -> (Kept, bool) {
    let error = match read(path) {
        Ok(kept) => return (kept.unwrap_or_default(), false),
        Err(error) => error,
    };
    let (hint, stuck) = match files::set_aside(path) {
        Ok(aside) => (
            format!(
                "it was moved to {}. /auto-merge turns it on again",
                aside.display()
            ),
            false,
        ),
        Err(_) => (
            "check the permissions of the session's folder. Nothing is written over the file"
                .to_owned(),
            true,
        ),
    };
    ctx.warn(
        &format!("What Auto-Merge follows couldn't be read: {error}"),
        &hint,
    );
    (Kept::default(), stuck)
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
