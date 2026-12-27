//! `servo session search`: finding a session by what was said in it.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use servo_agent_core::host::HostState;
use servo_agent_core::search::{Found, Kind, Line, Query, search};
use servo_agent_core::{LoadedConfig, SessionStore, Skipped, Sources, storage};
use servo_agent_sdk::{
    FoundKind, FoundLine, FoundSession, Result as Answer, SearchItem, SessionId, SessionMeta,
    SessionQuery, SessionStatus,
};

use super::running::{self, Running};
use super::{fail, sources, stamp, status_text, store_in, warn, warn_skipped};
use crate::args::{Fail, SearchArgs};
use crate::manager::failed;
use crate::out::Out;
use crate::table::{printable, printable_json};
use crate::usage::Project;

/// How many sessions are found when nobody says how many.
const SESSIONS: usize = 50;

/// How many matching lines of each are shown.
const LINES: usize = 3;

pub(crate) fn run(args: &SearchArgs) -> Result<u8, Fail> {
    let sources = sources()?;
    let (store, cwd) = store_in(&sources)?;
    let mut out = Out::stdout();
    let mut query = Query::new(&args.text).ok_or_else(|| {
        Fail::new(
            "session search needs the words to look for",
            "there is no word between the quotes",
        )
    })?;
    query.since = args.since.as_ref().map(|day| day.as_str().to_owned());
    query.limit = args.limit.unwrap_or(SESSIONS);
    if !args.json {
        query.lines = LINES;
    }
    query = without_secrets(query, &sources);
    let home = super::home_in(&sources)?;
    let running = Running::read(&home).unwrap_or_else(|error| {
        warn(format_args!("{}", running::unread(&error)));
        Running::default()
    });
    let skipped = show(&store, &query, args, Path::new(&cwd), &running, &mut out)?;
    for skipped in &skipped {
        warn_skipped(skipped);
    }
    Ok(0)
}

/// `query` with the secrets taken out that `sources` name.
fn without_secrets(query: Query, sources: &Sources) -> Query {
    query.with_secrets(secrets(sources))
}

/// The secrets that the config in `sources` names.
///
/// A config that does not read is no reason to do nothing: the variables that are named like
/// secrets and the patterns are taken out all the same.
pub(super) fn secrets(sources: &Sources) -> Vec<String> {
    LoadedConfig::read(sources)
        .and_then(|loaded| loaded.config(None))
        .map(|config| config.credential_values_from_env(&sources.env))
        .unwrap_or_default()
}

/// Look in `store` for what a surface asks for, and hand each thing over until `stop` is
/// set or `tell` says that nobody takes it any more. It reads files for as long as it runs.
pub(crate) fn stream(
    store: &SessionStore,
    asked: &SessionQuery,
    stop: &AtomicBool,
    tell: impl Fn(Answer<SearchItem>) -> bool,
) {
    // Nothing is looked for, so nothing is found.
    let Some(mut query) = Query::new(&asked.text) else {
        return;
    };
    query.since.clone_from(&asked.since);
    query.limit = asked.limit;
    query.lines = LINES;
    if let Ok(sources) = sources() {
        query = without_secrets(query, &sources);
    }
    let dir = asked
        .project
        .clone()
        .or_else(|| std::env::current_dir().ok());
    let project = dir.as_deref().map(Project::of);
    let here = |dir: &Path| project.as_ref().is_some_and(|project| project.holds(dir));
    let took = |item| {
        if !tell(item) {
            stop.store(true, Ordering::Relaxed);
        }
    };
    let only_here = asked.project.is_some();
    let done = search(store, &query, here, only_here, stop, |found| {
        let archived = is_archived(store, &found.meta);
        took(Ok(SearchItem::Found(told(found).with_archived(archived))));
    });
    match done {
        Ok(skipped) => {
            for Skipped { id, error } in skipped {
                let unread = servo_agent_sdk::Skipped::new(id, error.to_string());
                took(Ok(SearchItem::Unread(unread)));
            }
        }
        Err(error) => took(Err(failed(fail(error)))),
    }
}

/// Whether a session that was found is archived.
fn is_archived(store: &SessionStore, meta: &SessionMeta) -> bool {
    let marks = storage::marks(store, std::slice::from_ref(meta));
    !marks.archived.is_empty()
}

/// `found` as a surface has it.
fn told(found: Found) -> FoundSession {
    let lines = found.lines.into_iter().map(|line| {
        let kind = match line.kind {
            Kind::Title => FoundKind::Title,
            Kind::Prompt => FoundKind::Prompt,
            Kind::Reply => FoundKind::Reply,
            Kind::Command => FoundKind::Command,
        };
        let seq = line.seq.unwrap_or_default();
        FoundLine::new(line.session, seq, line.at, kind, line.text)
    });
    FoundSession::new(found.meta, lines.collect(), found.more)
}

fn show<W: std::io::Write>(
    store: &SessionStore,
    query: &Query,
    args: &SearchArgs,
    cwd: &Path,
    running: &Running,
    out: &mut Out<W>,
) -> Result<Vec<Skipped>, Fail> {
    let project = Project::of(cwd);
    let stop = AtomicBool::new(false);
    let mut wrote = Ok(());
    let mut first = true;
    let here = |dir: &Path| project.holds(dir);
    let skipped = search(store, query, here, args.here, &stop, |found| {
        if wrote.is_err() || out.is_closed() {
            return;
        }
        let archived = is_archived(store, &found.meta);
        wrote = match args.json {
            true => objects(&found, running, archived, out),
            false => out.text(text(&found, running, archived, first)),
        };
        first = false;
        if wrote.is_err() || out.is_closed() {
            stop.store(true, Ordering::Relaxed);
        }
    })
    .map_err(fail)?;
    wrote?;
    if first && !args.json {
        out.line("No session matches.")?;
    }
    Ok(skipped)
}

/// A found session as a person reads it.
fn text(found: &Found, running: &Running, archived: bool, first: bool) -> String {
    let meta = &found.meta;
    let title = meta.title.as_deref().unwrap_or("Untitled session");
    let mut head = vec![printable(title), stamp(&meta.updated_at)];
    head.push(printable(&meta.cwd));
    head.extend(
        Some(running.status(meta))
            .filter(|status| !status.is_empty())
            .map(str::to_owned),
    );
    if archived {
        head.push("archived".to_owned());
    }
    head.push(meta.id.to_string());
    let mut text = match first {
        true => String::new(),
        false => "\n".to_owned(),
    };
    text.push_str(&head.join("  "));
    text.push('\n');
    // The title is there already.
    for line in found.lines.iter().filter(|line| line.kind != Kind::Title) {
        let mark = match line.kind {
            Kind::Command => "$ ",
            Kind::Prompt => "> ",
            _ => "",
        };
        text.push_str(&format!("  {mark}{}\n", printable(&line.text)));
    }
    if found.more > 0 {
        text.push_str(&format!("  and {} more\n", found.more));
    }
    text
}

/// A matching line as `--json` has it.
#[derive(Serialize)]
struct Match<'a> {
    session_id: &'a SessionId,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_id: Option<&'a SessionId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
    cwd: &'a str,
    state: &'static str,
    archived: bool,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    seq: Option<u64>,
    at: &'a str,
    line: &'a str,
}

fn objects<W: std::io::Write>(
    found: &Found,
    running: &Running,
    archived: bool,
    out: &mut Out<W>,
) -> Result<(), Fail> {
    let meta = &found.meta;
    for line in &found.lines {
        let Line { session, text, .. } = line;
        let object = Match {
            session_id: &meta.id,
            agent_id: (*session != meta.id).then_some(session),
            title: meta.title.as_deref(),
            cwd: &meta.cwd,
            state: state(meta, running),
            archived,
            kind: match line.kind {
                Kind::Title => "title",
                Kind::Prompt => "prompt",
                Kind::Reply => "reply",
                Kind::Command => "command",
            },
            seq: line.seq,
            at: &line.at,
            line: text,
        };
        let object = serde_json::to_string(&object).map_err(|error| {
            Fail::new(
                format!("a match could not be serialized: {error}"),
                "this is a bug in servo",
            )
        })?;
        out.line(printable_json(object))?;
    }
    Ok(())
}

/// What a session does while it runs, or how it was left.
fn state(meta: &SessionMeta, running: &Running) -> &'static str {
    match running.of(&meta.id).map(|host| host.state) {
        Some(HostState::Working) => "working",
        Some(HostState::NeedsYou) => "needs_you",
        Some(HostState::Idle | HostState::Ending) => "idle",
        None => match meta.status {
            SessionStatus::Idle | SessionStatus::Active => "saved",
            status => status_text(status),
        },
    }
}

#[cfg(test)]
mod tests;
