//! Keeping stored sessions within the space they may take.
//!
//! A session is a small conversation and large extras beside it, so what goes is the
//! extras, from the sessions used longest ago. A conversation goes only when the person
//! has set that, and extras alone do not make enough room. A session and the agents it
//! started are one unit: they are used, kept, trimmed, and deleted together.
//!
//! Nothing here touches a session that is open, that the person keeps, or that a crash
//! left with commands that may still run. See `spec/tech/storage.md`.

mod archiving;
mod deleting;
mod index;
mod kinds;
mod over;
mod record;
mod room;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use servo_agent_sdk::{JOBS_DIR, REAPED_FILE, SESSION_RUN_DIR, SessionId, SessionMeta};

use crate::clock::{millis_of, rfc3339_millis};
use crate::config::{OverLimit, StorageConfig};
use crate::store::{LockedDir, SessionStore, StoreError, last_activity};

pub use archiving::{Marks, archive, marks, pin, start_from, started_from};
pub(crate) use deleting::going;
pub use deleting::{Contents, Deleting, Going, GoingBranch, GoingRef, GoingWorktree, contents};
use index::Index;
pub use index::Sizes;
pub(crate) use index::trimming;
pub use kinds::{Kinds, remove, space};
pub(crate) use kinds::{OUTPUTS, hold_output_number, inside, output_number};
use kinds::{empty_temporary, temporary};
pub use over::{Deletes, Gone, Holding, Plan};
pub(crate) use record::Record;
pub use room::{Room, full};

/// How long after a pass the next one is due.
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// What the files in a temporary folder are called where a pass says what it removed.
const TEMPORARY: &str = "temporary files";

/// The most a pass that nobody asked for works for. The next start goes on with it.
const DAILY_WORK: Duration = Duration::from_secs(10);

/// A session a person started, with the agents below it.
#[derive(Clone, Debug)]
pub struct Unit {
    /// The session the others belong to.
    pub top: SessionMeta,
    /// Every session of the unit, `top` first.
    pub members: Vec<SessionId>,
    /// When any of them was last used, as the log states it.
    pub last_used: String,
    /// The space all of them take.
    pub sizes: Sizes,
    /// Whether the person keeps it.
    pub kept: bool,
    /// Whether a process has it open, which only a [`survey`] looks at.
    pub open: bool,
}

/// What stored sessions take.
#[derive(Clone, Debug, Default)]
pub struct Survey {
    /// The one used longest ago first.
    pub units: Vec<Unit>,
    /// The space of sessions that cannot be read, which nothing is removed from.
    pub unreadable: u64,
    /// Sessions that a file system error kept from being measured, and why. They count
    /// as empty.
    pub unmeasured: Vec<(SessionId, String)>,
}

impl Survey {
    /// The space all of it takes.
    #[must_use]
    pub fn total(&self) -> u64 {
        let units: u64 = self.units.iter().map(|unit| unit.sizes.total()).sum();
        units + self.unreadable
    }

    /// What a pass that does as `trim` says would remove, going by the sizes alone.
    #[must_use]
    pub fn due(&self, trim: &Trim) -> Due {
        self.due_at(trim, SystemTime::now())
    }

    fn due_at(&self, trim: &Trim, now: SystemTime) -> Due {
        let now = millis_of(&rfc3339_millis(now)).unwrap_or(0);
        let mut due = Due::default();
        let mut total = self.total();
        let untouched = |unit: &Unit| unit.kept || unit.open;
        let (by_age, by_size): (Vec<_>, Vec<_>) =
            self.units.iter().partition(|unit| trim.is_old(unit, now));
        for (units, goes) in [
            (&by_age, trim.temporary != Temporary::Leave),
            (&by_size, trim.temporary == Temporary::Every),
        ] {
            let units = units.iter().filter(|unit| goes && !untouched(unit));
            due.temporary += units.map(|unit| unit.sizes.temporary).sum::<u64>();
        }
        total = total.saturating_sub(due.temporary);
        let mut left = total;
        let mut take = |unit: &Unit, down_to: Option<u64>| {
            let mut bytes = 0;
            for kind in &trim.kinds {
                if !untouched(unit) && down_to.is_none_or(|enough| total > enough) {
                    bytes += unit.sizes.kind(kind);
                    total = total.saturating_sub(unit.sizes.kind(kind));
                }
            }
            due.sessions += usize::from(bytes > 0);
            due.bytes += bytes;
            total
        };
        for unit in by_age {
            left = take(unit, None);
        }
        let Some(limit) = trim.limit.filter(|limit| left > *limit) else {
            return due;
        };
        for unit in by_size {
            left = take(unit, Some(enough(limit)));
        }
        if left <= limit {
            return due;
        }
        for unit in &self.units {
            if left <= enough(limit) {
                break;
            }
            if unit.open || !trim.may_delete(unit) {
                continue;
            }
            // All that may be trimmed is gone from every session by then.
            let trimmed = trim.kinds.iter().map(|kind| unit.sizes.kind(kind));
            let gone = trimmed.sum::<u64>() + unit.sizes.temporary;
            let rest = unit.sizes.total().saturating_sub(gone);
            due.deleted += 1;
            due.deleted_bytes += rest;
            left = left.saturating_sub(rest);
        }
        due
    }
}

/// What a pass would remove.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Due {
    /// From how many sessions something goes that `Trim::kinds` lists.
    pub sessions: usize,
    /// About how much of that.
    pub bytes: u64,
    /// About how much there is in the temporary folders that are emptied.
    pub temporary: u64,
    /// How many whole sessions go when that is not enough, if none of them holds work.
    pub deleted: usize,
    /// About how much more that frees.
    pub deleted_bytes: u64,
}

/// Where a pass over `limit` stops: below it, so that the next few kilobytes do not
/// start it again.
fn enough(limit: u64) -> u64 {
    limit / 10 * 9
}

/// Whose temporary folder a pass empties. What is in one is of no use once its session
/// has ended, whatever the settings say about the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Temporary {
    /// Nobody's.
    Leave,
    /// That of a session that was named, or that is old enough.
    Chosen,
    /// That of every session that is closed and not kept.
    Every,
}

/// Which sessions may be deleted whole, with their conversations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Whole {
    /// None.
    None,
    /// Those used longest ago, as many as it takes.
    Any,
    /// The same, among these, which the person has agreed to.
    Of(Vec<SessionId>),
}

/// Which sessions to trim, and of what.
#[derive(Clone, Debug)]
pub struct Trim {
    /// What to remove, in this order.
    pub kinds: Vec<String>,
    /// The most that all sessions may take. Those used longest ago go first.
    pub limit: Option<u64>,
    /// Trim every session unused for this many days, under the limit too.
    pub after_days: Option<u64>,
    /// Trim this session and no other, however recent it is.
    pub only: Option<SessionId>,
    /// Whose temporary folder to empty.
    pub temporary: Temporary,
    /// What to delete when the rest is not enough to stay under `limit`.
    pub whole: Whole,
    /// A session that is about to be opened, which is not deleted.
    pub spare: Option<SessionId>,
    /// Remove nothing, and answer what would go.
    pub dry_run: bool,
}

impl Trim {
    /// What `config` says is done by itself.
    #[must_use]
    pub fn by(config: &StorageConfig) -> Self {
        Self {
            kinds: config.trim.clone(),
            limit: config.limit,
            after_days: config.trim_after_days,
            only: None,
            temporary: Temporary::Every,
            whole: match config.over_limit {
                OverLimit::Delete => Whole::Any,
                OverLimit::Trim | OverLimit::Warn => Whole::None,
            },
            spare: None,
            dry_run: false,
        }
    }

    /// What a pass that nobody asked for does.
    #[must_use]
    pub fn by_itself(config: &StorageConfig) -> Self {
        match config.over_limit {
            OverLimit::Trim | OverLimit::Delete => Self::by(config),
            OverLimit::Warn => Self::temporary(),
        }
    }

    /// What is done by itself when the settings say that nothing is to be trimmed.
    #[must_use]
    pub fn temporary() -> Self {
        Self {
            kinds: Vec::new(),
            limit: None,
            after_days: None,
            only: None,
            temporary: Temporary::Every,
            whole: Whole::None,
            spare: None,
            dry_run: false,
        }
    }

    /// Whether `unit` may be deleted whole, going by this alone.
    fn may_delete(&self, unit: &Unit) -> bool {
        let spared = self.spare.as_ref();
        let named = match &self.whole {
            Whole::None => false,
            Whole::Any => true,
            Whole::Of(agreed) => agreed.contains(&unit.top.id),
        };
        named && !unit.kept && !spared.is_some_and(|id| unit.members.contains(id))
    }

    /// Whether `unit` has gone unused for long enough at `now`, in milliseconds.
    fn is_old(&self, unit: &Unit, now: u64) -> bool {
        self.after_days.is_some_and(|days| {
            let kept_for = days.saturating_mul(24 * 60 * 60 * 1000);
            // A date that does not read says nothing about the age.
            millis_of(&unit.last_used).is_some_and(|used| used.saturating_add(kept_for) <= now)
        })
    }
}

/// What a pass did.
#[derive(Debug, Default)]
pub struct Trimmed {
    /// What was removed, or would be.
    pub freed: Vec<Freed>,
    /// Sessions something could not be removed from, and why.
    pub failed: Vec<(SessionId, String)>,
    /// The sessions that were deleted whole, or would be.
    pub deleted: Vec<Gone>,
    /// Sessions that were not deleted, because work would go with them or be forgotten.
    pub holding: Vec<Holding>,
    /// What is still there of a session that was deleted, which the next start removes.
    pub left: Vec<String>,
    /// The space all sessions take after it.
    pub total: u64,
    /// Whether it ran out of time before it was through.
    pub unfinished: bool,
}

/// What was removed from one session and its agents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Freed {
    /// The session.
    pub id: SessionId,
    /// What it is called, when it has a title.
    pub title: Option<String>,
    /// The space that was freed, by kind.
    pub kinds: BTreeMap<String, u64>,
}

impl Trimmed {
    /// The space that trimming freed, without the sessions that were deleted.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.freed
            .iter()
            .flat_map(|freed| freed.kinds.values())
            .sum()
    }

    /// Whether nothing was removed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.freed.is_empty() && self.deleted.is_empty()
    }
}

/// Why a trim that was asked for did not happen.
#[derive(Debug)]
pub enum TrimRefusal {
    /// Another process is trimming.
    Busy,
    /// The one session it was for is open.
    Open(SessionId),
    /// The one session it was for is kept.
    Kept(SessionId),
    /// The one session it was for may have left commands running.
    Unsettled(SessionId),
    /// The one session it was for is an agent of another.
    Agent {
        /// The session that was named.
        id: SessionId,
        /// The one it belongs to.
        top: SessionId,
    },
    /// The store could not be read.
    Store(StoreError),
}

impl From<StoreError> for TrimRefusal {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl std::fmt::Display for TrimRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => write!(f, "another servo process is trimming stored sessions"),
            Self::Open(id) => write!(f, "session {id} or one of its agents is open"),
            Self::Kept(id) => write!(f, "session {id} is kept"),
            Self::Unsettled(id) => write!(
                f,
                "session {id} was cut off and may have left commands running"
            ),
            Self::Agent { id, top } => {
                write!(f, "session {id} is an agent of session {top}")
            }
            Self::Store(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for TrimRefusal {}

/// What a daily pass found.
#[derive(Debug)]
pub struct Daily {
    /// What it removed.
    pub trimmed: Trimmed,
    /// The largest sessions, when the total is still over the limit.
    pub over: Vec<Unit>,
}

/// What every stored session takes, read without keeping a lock and without writing.
///
/// Sessions of runs that are not saved are left out: they go when their run ends.
pub fn survey(store: &SessionStore, kinds: &Kinds) -> Result<Survey, StoreError> {
    let mut index = Index::read(store);
    let mut survey = survey_with(store, kinds, &mut index)?;
    let held = crate::parallel::each(&survey.units, |unit| {
        store.holder(&unit.top.id).is_ok_and(|by| by.is_some())
    });
    for (unit, open) in survey.units.iter_mut().zip(held) {
        unit.open = open;
    }
    Ok(survey)
}

fn survey_with(
    store: &SessionStore,
    kinds: &Kinds,
    index: &mut Index,
) -> Result<Survey, StoreError> {
    let listed = store.list(None)?;
    let mut unmeasured = Vec::new();
    let family = Family::of(&listed.entries);
    let mut units: BTreeMap<SessionId, Unit> = BTreeMap::new();
    // Tops first, so that each unit is there when its agents come.
    let (tops, agents): (Vec<_>, Vec<_>) = listed
        .entries
        .into_iter()
        .partition(|meta| family.top(&meta.id) == meta.id);
    let metas: Vec<_> = tops.into_iter().chain(agents).collect();
    let known = &*index;
    let looked = crate::parallel::each(&metas, |meta| {
        let dir = store.dir(&meta.id)?;
        let sizes = known.sizes(store, kinds, &meta.id, &dir);
        let used = last_activity(&dir).unwrap_or_else(|| meta.updated_at.clone());
        // One whose record does not read could be a kept one.
        let kept = Record::read(&dir).map_or(true, |record| record.kept);
        Ok::<_, StoreError>((sizes, used, kept))
    });
    for (meta, looked) in metas.into_iter().zip(looked) {
        let (sizes, used, kept) = looked?;
        let sizes = match sizes {
            Ok((sizes, measured)) => {
                if let Some(measured) = measured {
                    index.keep(&meta.id, measured);
                }
                sizes
            }
            Err(error) => {
                unmeasured.push((meta.id.clone(), error.to_string()));
                Sizes::default()
            }
        };
        let top = family.top(&meta.id);
        match units.get_mut(&top) {
            Some(unit) => {
                unit.sizes.add(&sizes);
                unit.last_used = used.max(std::mem::take(&mut unit.last_used));
                unit.kept |= kept;
                unit.members.push(meta.id);
            }
            None => {
                units.insert(
                    top,
                    Unit {
                        members: vec![meta.id.clone()],
                        top: meta,
                        last_used: used,
                        sizes,
                        kept,
                        open: false,
                    },
                );
            }
        }
    }
    let mut unreadable = 0;
    for skipped in &listed.skipped {
        let dir = store.dir(&skipped.id)?;
        if let Ok((sizes, measured)) = index.sizes(store, kinds, &skipped.id, &dir) {
            unreadable += sizes.total();
            if let Some(measured) = measured {
                index.keep(&skipped.id, measured);
            }
        }
    }
    let mut units: Vec<Unit> = units.into_values().collect();
    units.sort_by(|a, b| {
        a.last_used
            .cmp(&b.last_used)
            .then_with(|| a.top.id.cmp(&b.top.id))
    });
    Ok(Survey {
        units,
        unreadable,
        unmeasured,
    })
}

/// Which session started which.
pub(crate) struct Family {
    /// Every stored session, with the one that started it.
    parents: HashMap<SessionId, Option<SessionId>>,
}

impl Family {
    pub(crate) fn of(stored: &[SessionMeta]) -> Self {
        let parents = stored
            .iter()
            .map(|meta| (meta.id.clone(), meta.parent_id.clone()))
            .collect();
        Self { parents }
    }

    /// The session at the top of the one `id` is in. An agent whose parent is gone is a
    /// unit of its own.
    pub(crate) fn top(&self, id: &SessionId) -> SessionId {
        let mut top = id;
        let mut seen = HashSet::from([id]);
        while let Some(Some(parent)) = self.parents.get(top) {
            // A log that a person edited can name a circle.
            if !self.parents.contains_key(parent) || !seen.insert(parent) {
                break;
            }
            top = parent;
        }
        top.clone()
    }
}

/// Trim stored sessions as `trim` says.
///
/// # Errors
///
/// Another process is trimming, the store does not read, or the one session it is for
/// is not to be touched.
pub fn trim(
    store: &SessionStore,
    kinds: &Kinds,
    trim: &Trim,
    deletes: &dyn Deletes,
) -> Result<Trimmed, TrimRefusal> {
    let pass = index::Pass::begin(store)
        .map_err(TrimRefusal::Store)?
        .ok_or(TrimRefusal::Busy)?;
    let mut index = Index::read(store);
    let survey = survey_with(store, kinds, &mut index)?;
    let timing = Timing::new(SystemTime::now(), None);
    let mut done = run(store, kinds, &pass, &survey, trim, timing)?;
    over::Over {
        store,
        pass: &pass,
        trim,
        deletes,
        until: None,
    }
    .delete(&survey, &mut done, None);
    if !trim.dry_run {
        remember(index, &survey, &done);
    }
    Ok(done)
}

/// The pass that nobody asked for, when it is due. `None` when it is not, or when
/// another process is at it.
///
/// # Errors
///
/// The store does not read.
pub fn daily(
    store: &SessionStore,
    kinds: &Kinds,
    config: &StorageConfig,
    deletes: &dyn Deletes,
    spare: Option<SessionId>,
) -> Result<Option<Daily>, StoreError> {
    let timing = (SystemTime::now(), DAILY_WORK);
    daily_at(store, kinds, config, deletes, spare, timing)
}

fn daily_at(
    store: &SessionStore,
    kinds: &Kinds,
    config: &StorageConfig,
    deletes: &dyn Deletes,
    spare: Option<SessionId>,
    (now, work): (SystemTime, Duration),
) -> Result<Option<Daily>, StoreError> {
    if !store.root().is_dir() || !Index::read(store).due(now, EVERY) {
        return Ok(None);
    }
    let started = Instant::now();
    let Some(pass) = index::Pass::begin(store)? else {
        return Ok(None);
    };
    // Another process can have finished one since.
    let mut index = Index::read(store);
    if !index.due(now, EVERY) {
        return Ok(None);
    }
    let survey = survey_with(store, kinds, &mut index)?;
    let mut trim = Trim::by_itself(config);
    trim.spare = spare;
    let until = Some(started + work);
    let timing = Timing::new(now, until);
    let mut trimmed =
        run(store, kinds, &pass, &survey, &trim, timing).map_err(|refusal| match refusal {
            TrimRefusal::Store(error) => error,
            // The rest are about one session that was named.
            other => StoreError::Corrupt {
                path: store.root().to_path_buf(),
                reason: other.to_string(),
            },
        })?;
    over::Over {
        store,
        pass: &pass,
        trim: &trim,
        deletes,
        until,
    }
    .delete(&survey, &mut trimmed, Some(&mut index));
    index.passed(now, trimmed.unfinished);
    let gone: HashSet<SessionId> = trimmed.deleted.iter().map(|gone| gone.id.clone()).collect();
    // With those of a pass that was cut short, which nobody was told of.
    let told = index.tell();
    remember(index, &survey, &trimmed);
    trimmed.deleted = told;
    let mut over = Vec::new();
    if !trimmed.unfinished && config.limit.is_some_and(|limit| trimmed.total > limit) {
        over = survey.units;
        over.retain(|unit| !gone.contains(&unit.top.id));
        over.sort_by_key(|unit| std::cmp::Reverse(unit.sizes.total()));
        over.truncate(3);
    }
    Ok(Some(Daily { trimmed, over }))
}

/// Keep the sizes `survey` found, but those of the sessions that something went from.
fn remember(mut index: Index, survey: &Survey, done: &Trimmed) {
    let changed: HashSet<&SessionId> = done
        .freed
        .iter()
        .map(|freed| &freed.id)
        .chain(done.failed.iter().map(|(id, _)| id))
        .chain(done.deleted.iter().map(|gone| &gone.id))
        .collect();
    for unit in &survey.units {
        if unit.members.iter().any(|id| changed.contains(id)) {
            unit.members.iter().for_each(|id| index.forget(id));
        }
    }
    index.write(survey);
}

/// When a pass runs.
struct Timing {
    /// The time that ages are counted to.
    now: SystemTime,
    /// When to begin no other session.
    until: Option<Instant>,
}

/// What goes from one session.
#[derive(Clone, Copy)]
struct Goes<'a> {
    kinds: &'a [String],
    /// What is in its temporary folder too.
    temporary: bool,
}

impl Goes<'_> {
    /// Whether `unit` has any of it.
    fn is_in(self, unit: &Unit) -> bool {
        self.temporary && unit.sizes.temporary > 0
            || self.kinds.iter().any(|kind| unit.sizes.kind(kind) > 0)
    }
}

impl Timing {
    fn new(now: SystemTime, until: Option<Instant>) -> Self {
        Self { now, until }
    }
}

/// One pass over `survey`.
fn run(
    store: &SessionStore,
    kinds: &Kinds,
    pass: &index::Pass,
    survey: &Survey,
    trim: &Trim,
    timing: Timing,
) -> Result<Trimmed, TrimRefusal> {
    let mut done = Trimmed {
        total: survey.total(),
        ..Trimmed::default()
    };
    let at = rfc3339_millis(timing.now);
    let all = Goes {
        kinds: &trim.kinds,
        temporary: trim.temporary != Temporary::Leave,
    };
    if let Some(id) = &trim.only {
        let unit = survey
            .units
            .iter()
            .find(|unit| unit.members.contains(id))
            .ok_or_else(|| StoreError::NotFound(id.clone()))?;
        if unit.top.id != *id {
            return Err(TrimRefusal::Agent {
                id: id.clone(),
                top: unit.top.id.clone(),
            });
        }
        let held = hold(store, kinds, pass, unit, trim.dry_run).map_err(|why| match why {
            Untouched::Kept => TrimRefusal::Kept(id.clone()),
            Untouched::Unsettled => TrimRefusal::Unsettled(id.clone()),
            Untouched::Open | Untouched::Used => TrimRefusal::Open(id.clone()),
            Untouched::Failed(error) => TrimRefusal::Store(error),
        })?;
        held.trim(unit, all, &at, None, &mut done);
        return Ok(done);
    }

    let now = millis_of(&at).unwrap_or(0);
    // `true` once there is no time for another session.
    let visit = |unit: &Unit, goes: Goes<'_>, down_to: Option<u64>, done: &mut Trimmed| {
        if unit.kept || !goes.is_in(unit) {
            return false;
        }
        if timing.until.is_some_and(|until| Instant::now() >= until) {
            done.unfinished = true;
            return true;
        }
        match hold(store, kinds, pass, unit, trim.dry_run) {
            Ok(held) => held.trim(unit, goes, &at, down_to, done),
            Err(Untouched::Failed(error)) => {
                done.failed.push((unit.top.id.clone(), error.to_string()));
            }
            Err(_) => {}
        }
        false
    };
    let (by_age, by_size): (Vec<_>, Vec<_>) =
        survey.units.iter().partition(|unit| trim.is_old(unit, now));
    for unit in by_age {
        if visit(unit, all, None, &mut done) {
            return Ok(done);
        }
    }
    if trim.temporary == Temporary::Every {
        let goes = Goes {
            kinds: &[],
            temporary: true,
        };
        for unit in &by_size {
            if visit(unit, goes, None, &mut done) {
                return Ok(done);
            }
        }
    }
    let Some(limit) = trim.limit.filter(|limit| done.total > *limit) else {
        return Ok(done);
    };
    let enough = enough(limit);
    let goes = Goes {
        temporary: false,
        ..all
    };
    for unit in by_size {
        if done.total <= enough || visit(unit, goes, Some(enough), &mut done) {
            break;
        }
    }
    Ok(done)
}

/// Why nothing is removed from a session.
enum Untouched {
    Open,
    Kept,
    Unsettled,
    /// It was used since it was looked at.
    Used,
    Failed(StoreError),
}

impl From<StoreError> for Untouched {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::SessionLocked { .. } => Self::Open,
            other => Self::Failed(other),
        }
    }
}

/// A unit nobody else has open.
///
/// Only the top session stays locked throughout, and each agent while something is
/// removed from it: a session can have a thousand agents, and a process cannot hold a
/// thousand files open.
struct Held<'a> {
    store: &'a SessionStore,
    kinds: &'a Kinds,
    top: LockedDir,
    dry_run: bool,
    _announced: index::Announced<'a>,
}

/// The lock on a unit's top session, once nobody has any of its members, none is kept,
/// and nothing they started may still run.
struct Locked<'a> {
    dir: LockedDir,
    /// When any of them was last used.
    used: String,
    announced: index::Announced<'a>,
}

/// Take the lock of `members`, the top session first.
fn lock_unit<'a>(
    store: &SessionStore,
    pass: &'a index::Pass,
    members: &[SessionId],
) -> Result<Locked<'a>, Untouched> {
    let announced = pass.announce(members).map_err(Untouched::Failed)?;
    let mut top = None;
    let mut used = String::new();
    for id in members {
        let locked = store.lock_now(id)?;
        let dir = locked.dir();
        if Record::read(dir).map_or(true, |record| record.kept) {
            return Err(Untouched::Kept);
        }
        if unsettled(dir) {
            return Err(Untouched::Unsettled);
        }
        used = used.max(last_activity(dir).unwrap_or_default());
        top.get_or_insert(locked);
    }
    let dir = top.ok_or(Untouched::Used)?;
    Ok(Locked {
        dir,
        used,
        announced,
    })
}

fn hold<'a>(
    store: &'a SessionStore,
    kinds: &'a Kinds,
    pass: &'a index::Pass,
    unit: &Unit,
    dry_run: bool,
) -> Result<Held<'a>, Untouched> {
    let locked = lock_unit(store, pass, &unit.members)?;
    if locked.used > unit.last_used {
        return Err(Untouched::Used);
    }
    Ok(Held {
        store,
        kinds,
        top: locked.dir,
        dry_run,
        _announced: locked.announced,
    })
}

/// Whether a crash left commands that may still run. The next resume settles them, and
/// needs what they wrote.
fn unsettled(dir: &Path) -> bool {
    let guarded = |dir: PathBuf| {
        fs::read_dir(dir).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| Path::new(&entry.file_name()).extension() == Some("guard".as_ref()))
        })
    };
    guarded(dir.join(SESSION_RUN_DIR))
        || guarded(dir.join(JOBS_DIR).join(SESSION_RUN_DIR))
        || dir.join(REAPED_FILE).exists()
}

impl Held<'_> {
    /// Remove what `goes`, the temporary files first and then one kind after another,
    /// until the total is at `down_to`.
    fn trim(
        &self,
        unit: &Unit,
        goes: Goes<'_>,
        at: &str,
        down_to: Option<u64>,
        done: &mut Trimmed,
    ) {
        let mut removed = BTreeMap::new();
        let temporary = goes.temporary.then_some(TEMPORARY);
        for kind in temporary
            .into_iter()
            .chain(goes.kinds.iter().map(String::as_str))
        {
            if down_to.is_some_and(|enough| done.total <= enough) {
                break;
            }
            let mut freed = 0;
            for id in &unit.members {
                match self.remove(id, kind, at) {
                    Ok(bytes) => freed += bytes,
                    Err(why) => done.failed.push((id.clone(), why)),
                }
            }
            if freed > 0 {
                removed.insert(kind.to_owned(), freed);
                done.total = done.total.saturating_sub(freed);
            }
        }
        if removed.is_empty() {
            return;
        }
        // A pass can come to a session for its temporary files, and again for the rest.
        let before = done.freed.iter_mut().find(|freed| freed.id == unit.top.id);
        match before {
            Some(freed) => freed.kinds.extend(removed),
            None => done.freed.push(Freed {
                id: unit.top.id.clone(),
                title: unit.top.title.clone(),
                kinds: removed,
            }),
        }
    }

    fn remove(&self, id: &SessionId, kind: &str, at: &str) -> Result<u64, String> {
        let agent;
        let dir = if *id == *self.top.id() {
            self.top.dir()
        } else {
            agent = self.store.lock_now(id).map_err(|error| error.to_string())?;
            agent.dir()
        };
        let removed = match (kind, self.dry_run) {
            (TEMPORARY, true) => temporary(dir),
            (TEMPORARY, false) => empty_temporary(dir),
            (_, true) => self.kinds.removable(dir, kind),
            (_, false) => self.kinds.remove(dir, kind, at),
        };
        removed.map_err(|error: io::Error| format!("{}: {error}", dir.display()))
    }
}

/// Keep the session `id` and its agents, or stop keeping them. Whether that changed
/// anything.
///
/// It can be open, in this process or another.
///
/// # Errors
///
/// There is no such session, it is an agent's, or the record cannot be written.
pub fn keep(store: &SessionStore, id: &SessionId, kept: bool) -> Result<bool, TrimRefusal> {
    whole(store, id)?;
    let dir = store.dir(id)?;
    let mut changed = false;
    Record::update(&dir, |record| {
        changed = record.kept != kept;
        record.kept = kept;
    })
    .map_err(|source| StoreError::Io { path: dir, source })?;
    Ok(changed)
}

/// The session `id` with its agents, itself first. An agent is refused: it goes with the
/// session that started it.
fn whole(store: &SessionStore, id: &SessionId) -> Result<Vec<SessionId>, TrimRefusal> {
    if !store.dir(id)?.is_dir() {
        return Err(StoreError::NotFound(id.clone()).into());
    }
    let listed = store.list(None)?.entries;
    let family = Family::of(&listed);
    let top = family.top(id);
    if top != *id {
        return Err(TrimRefusal::Agent {
            id: id.clone(),
            top,
        });
    }
    let agents = listed.into_iter().map(|meta| meta.id);
    let agents = agents.filter(|other| other != id && family.top(other) == *id);
    Ok(std::iter::once(id.clone()).chain(agents).collect())
}

/// Empty the temporary folders of the session `id` and its agents, which has just ended.
///
/// It does nothing when `id` is an agent's session, is kept, or is open again, when
/// commands of it may still run, or while another process trims. The daily pass comes to
/// what is left.
///
/// # Errors
///
/// The store does not read, or something cannot be removed.
pub fn ended(store: &SessionStore, id: &SessionId) -> Result<(), StoreError> {
    let Some(pass) = index::Pass::begin(store)? else {
        return Ok(());
    };
    let listed = store.list(None)?.entries;
    let family = Family::of(&listed);
    if family.top(id) != *id || !family.parents.contains_key(id) {
        return Ok(());
    }
    let agents = listed
        .iter()
        .filter(|meta| meta.id != *id && family.top(&meta.id) == *id);
    let members: Vec<SessionId> = std::iter::once(id.clone())
        .chain(agents.map(|meta| meta.id.clone()))
        .collect();
    let Ok(top) = lock_unit(store, &pass, &members) else {
        return Ok(());
    };
    let mut index = Index::read(store);
    let mut emptied = Ok(());
    for member in &members {
        index.forget(member);
        let agent = match member == id {
            true => None,
            false => Some(store.lock_now(member)?),
        };
        let dir = agent.as_ref().unwrap_or(&top.dir).dir();
        if let Err(source) = empty_temporary(dir) {
            emptied = Err(StoreError::Io {
                path: dir.join(crate::store::SESSION_TMP_DIR),
                source,
            });
        }
    }
    index.save();
    emptied
}

/// The space that is free for this person on the disk that holds `path`.
///
/// # Errors
///
/// `path` is not there, or the file system does not say.
pub fn free_space(path: &Path) -> io::Result<u64> {
    let stat = nix::sys::statvfs::statvfs(path)?;
    // The types differ by platform.
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
    let free = (stat.blocks_available() as u64).saturating_mul(stat.fragment_size() as u64);
    Ok(free)
}

#[cfg(test)]
mod tests;
