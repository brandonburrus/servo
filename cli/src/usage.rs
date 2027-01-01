//! `servo usage`: the turns, requests, tokens, and cost of stored sessions.
//!
//! The budgeting plugin reads, groups, prices, and renders; this resolves which
//! stored sessions to hand it, from the session store the other session commands
//! share, and prints what it returns. Nothing here asks a provider anything.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use servo_agent_core::{
    ConfigOverride, EVENTS_FILE, SESSION_ENV, SessionStore, Sources, StoreError,
};
use servo_agent_plugin_budgeting::usage::{
    Day, Query, Report, Row, Scope, SessionSource, Unreadable, report, report_while,
};
use servo_agent_plugin_sdk::kept::{self, KeptUsage};
use servo_agent_plugin_sdk::{
    KEPT_FILE, PriceTable, Result as Answer, SessionId, Skipped, USAGE_DIR, Usage, UsageNews,
    UsageReport, UsageRow, Warning, WidgetCosts, grouped, joined, resume,
};

use crate::app::sources_for;
use crate::args::{Access, Fail, UsageArgs};
use crate::manager::failed;
use crate::out::Out;
use crate::table::{Gives, column};
use crate::verbs::Verb;
use crate::{sessions, table};

/// The variable the host sets in every command a session runs.
const SESSION_ID_ENV: &str = "SERVO_SESSION_ID";

/// What `usage` is about to report on, and what it passed over to get there.
struct Gathered {
    scope: Scope,
    /// What is kept of the deleted sessions in it.
    deleted: Vec<KeptUsage>,
    /// One line each, without the `warning:` label.
    warnings: Vec<Warning>,
    /// The sessions the store could not list, for the report to say it left out.
    skipped: Vec<Unreadable>,
    /// How many sessions have no folder to tell their project by.
    gone: usize,
}

/// The session to report on: the flag, else the session this command runs inside.
fn requested<'a>(flag: Option<&'a str>, inside: Option<&'a str>) -> Option<&'a str> {
    flag.or(inside.filter(|id| !id.is_empty()))
}

/// The sessions of one project: those of a folder's repository with all of its
/// worktrees, or of the folder alone outside Git.
pub(crate) struct Project {
    /// The main checkout, or the folder itself.
    root: PathBuf,
    /// Every checkout of the repository; empty outside one.
    checkouts: Vec<PathBuf>,
}

impl Project {
    pub(crate) fn of(cwd: &Path) -> Self {
        let checkouts = resume::checkouts(cwd);
        let root = resume::main_checkout(cwd)
            .unwrap_or_else(|| cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf()));
        Self { root, checkouts }
    }

    pub(crate) fn holds(&self, dir: &Path) -> bool {
        if self.checkouts.is_empty() {
            return dir.canonicalize().is_ok_and(|dir| dir == self.root);
        }
        resume::checkout_of(dir, &self.checkouts).is_some()
    }

    /// Whether the deleted session `usage` is of worked here, also in a folder that is gone.
    fn held(&self, usage: &KeptUsage) -> bool {
        let folder = usage.root.as_ref().or(usage.folder.as_ref());
        folder.is_some_and(|folder| {
            let folder = Path::new(folder);
            folder == self.root || self.holds(folder)
        })
    }
}

/// Resolve `requested` against the store, or take every stored session, or with
/// `here` those of the project the folder is in.
///
/// Every session is listed, children and forks included: a child spent real money,
/// and a fork's copied prefix is skipped by the plugin when it reads the log. A run
/// that is not saved counts in no total and answers nobody but itself: a session of
/// one is reported on only to a command running `inside` it.
fn gather(
    store: &SessionStore,
    requested: Option<&str>,
    inside: Option<&str>,
    here: Option<&Path>,
) -> Result<Gathered, Fail> {
    // Settled from the directory names alone, so a prefix that names no session
    // or several is said so before any log is read.
    let wanted = match requested.map(|prefix| store.resolve(prefix)).transpose() {
        Err(StoreError::Unsaved(id)) if inside == Some(id.as_str()) => Some(id),
        resolved => resolved.map_err(sessions::fail)?,
    };
    let listed = store.list(None).map_err(sessions::fail)?;

    let mut found = Vec::with_capacity(listed.entries.len());
    let unsaved: &[_] = if wanted.is_some() {
        &listed.unsaved
    } else {
        &[]
    };
    let project = here.map(Project::of);
    // A session whose folder is gone cannot be told to be of this project or not.
    let mut gone = 0;
    for meta in listed.entries.iter().chain(unsaved) {
        if let Some(project) = &project {
            let dir = Path::new(&meta.cwd);
            if !dir.is_dir() {
                gone += 1;
                continue;
            }
            if !project.holds(dir) {
                continue;
            }
        }
        found.push(SessionSource {
            id: meta.id.to_string(),
            title: meta.title.clone(),
            log: store
                .dir(&meta.id)
                .map_err(sessions::fail)?
                .join(EVENTS_FILE),
        });
    }

    let Some(id) = wanted else {
        let here_holds = |usage: &KeptUsage| project.as_ref().is_some_and(|it| it.held(usage));
        let scope = match &project {
            Some(project) => Scope::Here {
                root: project.root.display().to_string(),
                sessions: found,
            },
            None => Scope::All(found),
        };
        let mut warnings = sessions::skipped_warnings(&listed.skipped);
        let mut skipped: Vec<_> = listed
            .skipped
            .iter()
            .map(|skipped| Unreadable {
                id: skipped.id.to_string(),
                reason: skipped.error.to_string(),
            })
            .collect();
        // Read after the listing, so a session that is deleted meanwhile is not missed.
        let (kept, unread) = kept_beside(store);
        if let Some(unread) = unread {
            warnings.push(Warning::new(
                format!(
                    "what some deleted sessions used could not be read and is not counted, in {}: {}",
                    unread.id, unread.reason
                ),
                "delete that line, or the file to forget all of them",
            ));
            skipped.push(unread);
        }
        // The log of a session that is still stored says more.
        let stored: HashSet<&SessionId> = listed
            .entries
            .iter()
            .chain(&listed.unsaved)
            .map(|meta| &meta.id)
            .chain(listed.skipped.iter().map(|skipped| &skipped.id))
            .collect();
        let deleted = kept
            .into_iter()
            .filter(|usage| !usage.session.as_ref().is_some_and(|id| stored.contains(id)))
            .filter(|usage| match &scope {
                Scope::Here { .. } => here_holds(usage),
                _ => true,
            })
            .collect();
        if gone > 0 {
            let counted = match gone {
                1 => "1 session whose folder is gone cannot be placed and is".to_owned(),
                many => format!("{many} sessions whose folders are gone cannot be placed and are"),
            };
            warnings.push(Warning::new(
                format!("{counted} not counted"),
                "servo usage without --here counts every stored session",
            ));
        }
        return Ok(Gathered {
            scope,
            warnings,
            skipped,
            deleted,
            gone,
        });
    };
    // A session asked for by name that cannot be read is the answer to the
    // question, not something to skip past.
    if let Some(source) = found.into_iter().find(|source| source.id == id.as_str()) {
        return Ok(Gathered {
            scope: Scope::Session(source),
            deleted: Vec::new(),
            warnings: Vec::new(),
            skipped: Vec::new(),
            gone: 0,
        });
    }
    match listed.skipped.into_iter().find(|skipped| skipped.id == id) {
        Some(skipped) => Err(sessions::fail(skipped.error)),
        None => Err(Fail::new(
            format!("session {id} was never started, so it has no usage"),
            "servo session ls shows what is stored",
        )),
    }
}

/// What is kept of deleted sessions beside `store`, and what of it does not read.
fn kept_beside(store: &SessionStore) -> (Vec<KeptUsage>, Option<Unreadable>) {
    let home = store.root().parent().unwrap_or(Path::new("."));
    let unread = |reason| Unreadable {
        id: format!("{USAGE_DIR}/{KEPT_FILE}"),
        reason,
    };
    let kept = match kept::read(home) {
        Ok(kept) => kept,
        Err(error) => return (Vec::new(), Some(unread(error.to_string()))),
    };
    let lines: Vec<String> = kept.unread.iter().map(usize::to_string).collect();
    let why = match lines.as_slice() {
        [] => return (kept.usage, None),
        [line] => format!("line {line} is broken, or from a newer Servo"),
        lines => format!("lines {} are broken, or from a newer Servo", joined(lines)),
    };
    (kept.usage, Some(unread(why)))
}

/// Leave a summary beside the log of each session that was read whole, so the next
/// report can read it instead. The store may be read-only, and a session may be open
/// or changing, so nothing here reports a failure.
fn remember_usage(store: &SessionStore, from_log: &[String]) {
    const MOST_WRITERS: usize = 8;
    if from_log.is_empty() {
        return;
    }
    let next = AtomicUsize::new(0);
    let writers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MOST_WRITERS)
        .min(from_log.len());
    std::thread::scope(|scope| {
        for _ in 0..writers {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(id) = from_log.get(at) else {
                        break;
                    };
                    let _ = store.save_usage_if_closed(&SessionId::from(id.clone()));
                }
            });
        }
    });
}

/// What `servo usage` says: the report for stdout, and what it passed over.
struct Said {
    stdout: String,
    /// One line each, without the `warning:` label.
    warnings: Vec<Warning>,
}

/// Which session a report is asked for.
struct Asked<'a> {
    /// An id or a prefix, or nothing for every stored session.
    session: Option<&'a str>,
    /// The session the command runs inside.
    inside: Option<&'a str>,
    /// The folder whose project `--here` asked for.
    here: Option<&'a Path>,
}

/// The report for `asked`, as JSON or as a table.
fn say(
    store: &SessionStore,
    prices: &PriceTable,
    asked: Asked<'_>,
    since: Option<Day>,
    json: bool,
    access: Access,
) -> Result<Said, Fail> {
    let gathered = gather(store, asked.session, asked.inside, asked.here)?;
    let single = matches!(gathered.scope, Scope::Session(_));
    let outcome = report(
        &Query {
            scope: gathered.scope,
            deleted: gathered.deleted,
            since,
            // What the cache served moves the cost and the hit rate, and a
            // model that read them would read something that depends on whether
            // a request hit (S350), so a bash tool call is not shown them.
            cache_visible: access == Access::Human,
        },
        prices,
    );

    remember_usage(store, &outcome.from_log);
    let report = outcome.report.with_skipped(gathered.skipped);
    let mut warnings = gathered.warnings;
    // The one session a person asked for cannot be passed over: an empty
    // report would read as a session that used nothing.
    if let (true, Some(unreadable)) = (single, outcome.unreadable.first()) {
        return Err(Fail::new(
            format!(
                "the log of session {} could not be read: {}",
                unreadable.id, unreadable.reason
            ),
            "check that the session directory is readable",
        ));
    }
    let unreadable = outcome.unreadable.iter();
    for (ids, reason) in grouped(unreadable.map(|it| (&it.id, &it.reason))) {
        let logs = if ids.len() == 1 {
            "its log"
        } else {
            "their logs"
        };
        warnings.push(Warning::new(
            format!("skipped {}: could not read {logs}: {reason}", joined(&ids)),
            "check that the session directory is readable, then run servo usage again",
        ));
    }

    let stdout = if json {
        format!("{}\n", report.to_json())
    } else {
        report.render_text(|headers, rows| {
            let columns = headers.into_iter().map(|header| match header.as_str() {
                "MODEL" => column(header, Gives::Title),
                "TURNS" | "CACHE READ" | "CACHE WRITE" => column(header, Gives::Nothing).extra(),
                _ => column(header, Gives::Nothing),
            });
            table::render(columns.collect(), rows)
        })
    };
    Ok(Said { stdout, warnings })
}

/// Add up for a surface what the sessions of `store` used, or those of the project that
/// `project` is in, and tell of it until `stop` is set or `tell` says that nobody listens.
pub(crate) fn stream(
    store: &SessionStore,
    prices: &PriceTable,
    project: Option<&Path>,
    stop: &AtomicBool,
    tell: impl Fn(Answer<UsageNews>) -> bool,
) {
    let gathered = match gather(store, None, None, project) {
        Ok(gathered) => gathered,
        Err(error) => {
            tell(Err(failed(error)));
            return;
        }
    };
    let of = match &gathered.scope {
        Scope::Session(_) => 1,
        Scope::All(sessions) | Scope::Here { sessions, .. } => sessions.len(),
    };
    // A person sees no more than the hundredths of it.
    let step = (of / 100).max(1);
    let goes_on = |done: usize| {
        !stop.load(Ordering::Relaxed)
            && (!done.is_multiple_of(step) || tell(Ok(UsageNews::Read { done, of })))
    };
    let query = Query {
        scope: gathered.scope,
        deleted: gathered.deleted,
        since: None,
        cache_visible: true,
    };
    let outcome = report_while(&query, prices, goes_on);
    if !stop.load(Ordering::Relaxed) {
        remember_usage(store, &outcome.from_log);
    }
    let read = outcome.report.with_skipped(gathered.skipped);
    if !stop.load(Ordering::Relaxed) {
        tell(Ok(UsageNews::Report(
            told(&read).with_unplaced(gathered.gone),
        )));
    }
}

/// What the sessions of `store` cost by `now`: today, since Monday, and this month, by days in
/// UTC as everywhere in these reports.
pub(crate) fn costs(
    store: &SessionStore,
    prices: &PriceTable,
    now: jiff::Timestamp,
) -> Result<WidgetCosts, Fail> {
    let day = |at| jiff::tz::Offset::UTC.to_datetime(at).date();
    let today = day(now);
    let monday = today
        .saturating_sub(jiff::Span::new().days(i64::from(today.weekday().to_monday_zero_offset())));
    let first = today.first_of_month();
    let from = monday.min(first);
    let gathered = gather(store, None, None, None)?;
    // Nothing of what was written last before then counts.
    let is_new = |source: &SessionSource| {
        let changed = std::fs::metadata(&source.log).and_then(|meta| meta.modified());
        let changed = changed
            .ok()
            .and_then(|at| jiff::Timestamp::try_from(at).ok());
        changed.is_none_or(|at| day(at) >= from)
    };
    let sources = match gathered.scope {
        Scope::All(sources)
        | Scope::Here {
            sessions: sources, ..
        } => sources,
        Scope::Session(source) => vec![source],
    };
    let query = Query {
        scope: Scope::All(sources.into_iter().filter(is_new).collect()),
        deleted: gathered.deleted,
        since: Day::parse(&from.to_string()),
        cache_visible: true,
    };
    let outcome = report(&query, prices);
    remember_usage(store, &outcome.from_log);
    let since = |day: jiff::civil::Date| {
        let day = day.to_string();
        let rows = outcome
            .report
            .rows()
            .iter()
            .filter(|row| row.day() >= day.as_str());
        rows.map(|row| row.figures().cost_usd())
            .sum::<Option<f64>>()
    };
    Ok(WidgetCosts::new(since(today), since(monday), since(first)))
}

/// What the stored session `id` and everything below it cost, in trillionths of a dollar.
/// Nothing when that is not known of all of it.
pub(crate) fn cost_of(store: &SessionStore, id: &SessionId, prices: &PriceTable) -> Option<u64> {
    let mut sources = Vec::new();
    let mut due = vec![id.clone()];
    while let Some(id) = due.pop() {
        sources.push(SessionSource {
            id: id.to_string(),
            title: None,
            log: store.dir(&id).ok()?.join(EVENTS_FILE),
        });
        due.extend(store.children_of(&id).ok()?);
    }
    let query = Query {
        scope: Scope::All(sources),
        deleted: Vec::new(),
        since: None,
        cache_visible: true,
    };
    let outcome = report(&query, prices);
    remember_usage(store, &outcome.from_log);
    let whole = outcome.unreadable.is_empty() && outcome.report.unpriced_requests() == 0;
    whole.then(|| outcome.report.total().cost_units())?
}

/// `report` as a surface has it.
fn told(report: &Report) -> UsageReport {
    let priced: HashSet<&str> = report
        .rows()
        .iter()
        .filter(|row| row.figures().cost_units().is_some())
        .map(Row::model)
        .collect();
    let rows = report.rows().iter().map(|row| {
        let figures = row.figures();
        let mut usage = Usage::default();
        usage.input_tokens = figures.input_tokens();
        usage.output_tokens = figures.output_tokens();
        usage.cached_tokens = figures.cached_tokens();
        usage.cache_write_tokens = figures.cache_write_tokens();
        // A provider that says itself what it charged says nothing of a request that failed.
        // On a day with no other one that is no cost, which is not an unknown one.
        let cost = figures
            .cost_units()
            .or_else(|| priced.contains(row.model()).then_some(0));
        UsageRow::new(row.day(), row.model())
            .with_turns(figures.turns())
            .with_requests(figures.requests())
            .with_usage(usage)
            .with_cost(cost)
            .with_estimated(figures.estimated())
    });
    let unread = report
        .skipped()
        .iter()
        .map(|unread| Skipped::new(SessionId::from(unread.id.clone()), unread.reason.clone()));
    UsageReport::new(report.sessions(), rows.collect())
        .with_deleted(report.deleted())
        .with_unread(unread.collect())
}

/// The servo home a session command was started under, read from the session's own
/// directory.
///
/// The bash tool exports `$SESSION` as the absolute `<servo home>/sessions/<id>` of
/// the session it runs for. `SERVO_HOME` reaches the command as the person wrote it,
/// and a relative one means another directory once the command has done a `cd`, so
/// a report run from a subdirectory would look for the session's log, and the config
/// that prices it, somewhere that holds neither. Only a home that is missing or
/// relative is replaced: an absolute `SERVO_HOME` is a choice, and it is the same
/// directory wherever the command stands.
fn session_home(sources: &Sources) -> Option<PathBuf> {
    if sources.servo_home().is_some_and(|home| home.is_absolute()) {
        return None;
    }
    let id = sources
        .env
        .get(SESSION_ID_ENV)
        .filter(|id| !id.is_empty())?;
    let session = Path::new(sources.env.get(SESSION_ENV)?);
    if !session.is_absolute() || session.file_name()? != id.as_str() {
        return None;
    }
    let sessions = session.parent()?;
    if sessions.file_name()? != "sessions" {
        return None;
    }
    sessions.parent().map(Path::to_path_buf)
}

/// `sources` with the servo home, and the user config in it, taken from the session
/// this command runs inside where the environment does not name them reliably (see
/// [`session_home`]). A `SERVO_CONFIG` the person set is theirs and stays.
fn rooted_in_session(sources: Sources) -> Sources {
    let Some(home) = session_home(&sources) else {
        return sources;
    };
    let Some(text) = home.to_str() else {
        return sources;
    };
    let named_config = sources
        .env
        .get("SERVO_CONFIG")
        .is_some_and(|path| !path.is_empty());
    let sources = sources.with_env("SERVO_HOME", text);
    if named_config {
        sources
    } else {
        sources.with_user_config(home.join("config.json"))
    }
}

/// The report `args` asks for, over `sources`.
fn report_for(
    verb: &Verb,
    sources: &Sources,
    args: &UsageArgs,
    access: Access,
) -> Result<Said, Fail> {
    let (setup, _) = crate::app::load(verb, sources)?;

    let (store, _) = sessions::store_in(sources)?;
    let inside = sources.env.get(SESSION_ID_ENV).map(String::as_str);
    say(
        &store,
        &setup.pricing,
        Asked {
            // The project is asked for, also from inside one of its sessions.
            session: match args.here {
                true => None,
                false => requested(args.session.as_deref(), inside),
            },
            inside,
            here: args.here.then_some(sources.cwd.as_path()),
        },
        args.since.clone(),
        args.json,
        access,
    )
}

/// Run `servo usage` and return its exit status.
pub(crate) fn run(args: UsageArgs, verb: &Verb, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
    let sources = sources_for(verb.needs, overrides)?;
    let said = report_for(verb, &rooted_in_session(sources), &args, Access::from_env())?;
    for warning in &said.warnings {
        crate::style::say(crate::style::stderr(format_args!(
            "warning: {}",
            warning.message
        )));
    }
    let mut out = Out::stdout();
    out.text(said.stdout)?;
    Ok(0)
}

#[cfg(test)]
mod tests;
