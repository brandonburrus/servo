//! `servo usage`: the turns, requests, tokens, and cost of stored sessions.
//!
//! The budgeting plugin reads, groups, prices, and renders; this resolves which
//! stored sessions to hand it, from the session store the other session commands
//! share, and prints what it returns. Nothing here asks a provider anything.

use std::path::{Path, PathBuf};

use servo_agent_core::{
    ConfigOverride, EVENTS_FILE, SESSION_ENV, SessionStore, Sources, StoreError,
};
use servo_agent_plugin_budgeting::usage::{Day, Query, Scope, SessionSource, Unreadable, report};
use servo_agent_sdk::{PriceTable, Warning};

use crate::app::sources_for;
use crate::args::{Access, Fail, UsageArgs};
use crate::out::Out;
use crate::verbs::Verb;
use crate::{sessions, table};

/// The variable the host sets in every command a session runs.
const SESSION_ID_ENV: &str = "SERVO_SESSION_ID";

/// What `usage` is about to report on, and what it passed over to get there.
struct Gathered {
    scope: Scope,
    /// One line each, without the `warning:` label.
    warnings: Vec<Warning>,
    /// The sessions the store could not list, for the report to say it left out.
    skipped: Vec<Unreadable>,
}

/// The session to report on: the flag, else the session this command runs inside.
fn requested<'a>(flag: Option<&'a str>, inside: Option<&'a str>) -> Option<&'a str> {
    flag.or(inside.filter(|id| !id.is_empty()))
}

/// Resolve `requested` against the store, or take every stored session.
///
/// Every session is listed, children and forks included: a child spent real money,
/// and a fork's copied prefix is skipped by the plugin when it reads the log. A run
/// that is not saved counts in no total and answers nobody but itself: a session of
/// one is reported on only to a command running `inside` it.
fn gather(
    store: &SessionStore,
    requested: Option<&str>,
    inside: Option<&str>,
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
    for meta in listed.entries.iter().chain(unsaved) {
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
        return Ok(Gathered {
            scope: Scope::All(found),
            warnings: listed
                .skipped
                .iter()
                .map(sessions::skipped_warning)
                .collect(),
            skipped: listed
                .skipped
                .iter()
                .map(|skipped| Unreadable {
                    id: skipped.id.to_string(),
                    reason: skipped.error.to_string(),
                })
                .collect(),
        });
    };
    // A session asked for by name that cannot be read is the answer to the
    // question, not something to skip past.
    if let Some(source) = found.into_iter().find(|source| source.id == id.as_str()) {
        return Ok(Gathered {
            scope: Scope::Session(source),
            warnings: Vec::new(),
            skipped: Vec::new(),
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
    let gathered = gather(store, asked.session, asked.inside)?;
    let single = matches!(gathered.scope, Scope::Session(_));
    let outcome = report(
        &Query {
            scope: gathered.scope,
            since,
            // What the cache served moves the cost and the hit rate, and a
            // model that read them would read something that depends on whether
            // a request hit (S350), so a bash tool call is not shown them.
            cache_visible: access == Access::Human,
        },
        prices,
    );

    let report = outcome.report.with_skipped(gathered.skipped);
    let mut warnings = gathered.warnings;
    for unreadable in &outcome.unreadable {
        // The one session a person asked for cannot be passed over: an empty
        // report would read as a session that used nothing.
        if single {
            return Err(Fail::new(
                format!(
                    "the log of session {} could not be read: {}",
                    unreadable.id, unreadable.reason
                ),
                "check that the session directory is readable",
            ));
        }
        warnings.push(Warning::new(
            format!(
                "skipped {}: could not read its log: {}",
                unreadable.id, unreadable.reason
            ),
            "check that the session directory is readable, then run servo usage again",
        ));
    }

    let stdout = if json {
        format!("{}\n", report.to_json())
    } else {
        report.render_text(table::render)
    };
    Ok(Said { stdout, warnings })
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
            session: requested(args.session.as_deref(), inside),
            inside,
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
        eprintln!(
            "{}",
            crate::style::stderr(format_args!("warning: {}", warning.message))
        );
    }
    let mut out = Out::stdout();
    out.text(said.stdout)?;
    Ok(0)
}

#[cfg(test)]
mod tests;
