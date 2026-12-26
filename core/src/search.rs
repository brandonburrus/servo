//! Finding a session by what was said in it.
//!
//! There is no index: a search reads the logs, so nothing can be out of date. Most of a
//! log is output, which is not searched, and a line is read as an event only when its
//! bytes can hold what is looked for. See `spec/tech/session-library.md`.

mod words;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use servo_agent_sdk::{
    AssistantBlock, ContentPart, Event, EventPayload, LogReadError, Logged, SessionId, SessionMeta,
    display_safe, split_mentions, visit_committed,
};

use crate::redact::Redactions;
use crate::storage::top_of;
use crate::store::{EVENTS_FILE, SessionStore, Skipped, StoreError};
use words::Words;

/// The most logs that are read at once. More do not make a disk faster.
const READERS: usize = 8;

/// How far into a line its type is looked for. Only the number and the time come before it.
const TYPE_WITHIN: usize = 256;

/// The types of the events that hold what is searched.
const SEARCHED: [&[u8]; 4] = [
    b"user.message",
    b"model.response",
    b"tool.started",
    b"shell.started",
];

/// What to look for, and where.
#[derive(Clone, Debug)]
pub struct Query {
    words: Words,
    /// Only what was said on this day of UTC or later, as `YYYY-MM-DD`.
    pub since: Option<String>,
    /// How many sessions to find.
    pub limit: usize,
    /// How many matching lines to keep of each session, the newest.
    pub lines: usize,
    secrets: Vec<String>,
}

impl Query {
    /// Look for messages that hold every word of `text`, in any order and also inside a
    /// longer word. Words in quotes stay together, and `\"` is a quote mark. `None` when
    /// there is no word in it.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        Some(Self {
            words: Words::parse(text)?,
            since: None,
            limit: usize::MAX,
            lines: usize::MAX,
            secrets: Vec::new(),
        })
    }

    /// Take `secrets` out of what is found too, beside the variables and patterns that
    /// are always taken out.
    #[must_use]
    pub fn with_secrets(mut self, secrets: Vec<String>) -> Self {
        self.secrets = secrets;
        self
    }
}

/// What a matching line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The title of the session.
    Title,
    /// What the owner typed, or the task an agent was given.
    Prompt,
    /// What the model said.
    Reply,
    /// A command, or its description.
    Command,
}

/// A line that matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// The session whose log holds it: the one that was found, or one of its agents.
    pub session: SessionId,
    pub kind: Kind,
    /// The number of its event. A title has none.
    pub seq: Option<u64>,
    /// When it was said, or for a title when the session was last used.
    pub at: String,
    /// The words around the match, without secrets and control characters.
    pub text: String,
}

/// A session in which something matches.
#[derive(Clone, Debug)]
pub struct Found {
    pub meta: SessionMeta,
    /// The title when it matches, then the newest lines first.
    pub lines: Vec<Line>,
    /// How many more lines match.
    pub more: usize,
}

/// A session and its agents, which are searched as one.
struct Unit {
    top: SessionMeta,
    members: Vec<Member>,
}

struct Member {
    id: SessionId,
    /// The last event that is a copy of one in a session that is searched as well.
    copied: u64,
}

/// Why the reading of a log ended early.
enum Stopped {
    /// Nobody waits for the answer any more.
    Cancelled,
    /// A line that should be read does not.
    Damaged(String),
}

/// Search the sessions of `store`, and hand each one to `found` as soon as it and those
/// before it are read: the ones whose folder is `here` first, then the last used.
/// `only_here` leaves out the others. Setting `stop` ends the search.
///
/// Answers which sessions could not be read.
///
/// # Errors
///
/// The store itself cannot be read.
pub fn search(
    store: &SessionStore,
    query: &Query,
    here: impl Fn(&Path) -> bool,
    only_here: bool,
    stop: &AtomicBool,
    mut found: impl FnMut(Found),
) -> Result<Vec<Skipped>, StoreError> {
    let (units, mut skipped) = units(store, here, only_here)?;
    if query.limit == 0 {
        return Ok(skipped);
    }
    let redactions = Redactions::new(&query.secrets);
    let next = AtomicUsize::new(0);
    // Set when there is enough, which is not for the caller to see.
    let enough = AtomicBool::new(false);
    let ended = || stop.load(Ordering::Relaxed) || enough.load(Ordering::Relaxed);
    let readers = thread::available_parallelism().map_or(1, usize::from);
    let readers = readers.min(READERS).min(units.len());
    let (tell, told) = mpsc::channel();
    thread::scope(|scope| {
        for _ in 0..readers {
            let (tell, next, units, redactions, ended) =
                (tell.clone(), &next, &units, &redactions, &ended);
            scope.spawn(move || {
                while !ended() {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(unit) = units.get(at) else { break };
                    let read = unit.search(store, query, redactions, ended);
                    if tell.send((at, read)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tell);
        // They end in any order, and are handed over in theirs.
        let mut waiting = BTreeMap::new();
        let mut due = 0;
        let mut left = query.limit;
        for (at, read) in told {
            waiting.insert(at, read);
            while let Some((hit, unread)) = waiting.remove(&due) {
                due += 1;
                if ended() {
                    continue;
                }
                skipped.extend(unread);
                if let Some(hit) = hit {
                    found(hit);
                    left -= 1;
                    enough.store(left == 0, Ordering::Relaxed);
                }
            }
        }
    });
    Ok(skipped)
}

/// What is searched, in the order it is shown in, and what of it cannot be read.
fn units(
    store: &SessionStore,
    here: impl Fn(&Path) -> bool,
    only_here: bool,
) -> Result<(Vec<Unit>, Vec<Skipped>), StoreError> {
    let listed = store.list(None)?;
    let stored: HashSet<SessionId> = listed.entries.iter().map(|meta| meta.id.clone()).collect();
    let parents: HashMap<SessionId, SessionId> = listed
        .entries
        .iter()
        .filter_map(|meta| Some((meta.id.clone(), meta.parent_id.clone()?)))
        .collect();
    let mut agents: HashMap<SessionId, Vec<SessionMeta>> = HashMap::new();
    let mut tops = Vec::new();
    for meta in listed.entries {
        let top = top_of(&meta.id, &parents, &stored);
        match top == meta.id {
            true => tops.push(meta),
            false => agents.entry(top).or_default().push(meta),
        }
    }
    // Many sessions share a folder, and finding its project reads the disk.
    let mut placed: HashMap<String, bool> = HashMap::new();
    let mut is_here = |cwd: &str| match placed.get(cwd) {
        Some(known) => *known,
        None => {
            let known = here(Path::new(cwd));
            placed.insert(cwd.to_owned(), known);
            known
        }
    };
    let (mut first, others): (Vec<_>, Vec<_>) =
        tops.into_iter().partition(|meta| is_here(&meta.cwd));
    if !only_here {
        first.extend(others);
    }
    // A copy stands in for a source that is not searched.
    let searched: HashSet<SessionId> = first.iter().map(|meta| meta.id.clone()).collect();
    let member = |meta: &SessionMeta| Member {
        id: meta.id.clone(),
        copied: meta
            .forked_from
            .as_ref()
            .filter(|from| searched.contains(&from.session_id))
            .map_or(0, |from| from.seq),
    };
    let units = first
        .into_iter()
        .map(|top| {
            let agents = agents.remove(&top.id).unwrap_or_default();
            let members = std::iter::once(&top).chain(&agents).map(member).collect();
            Unit { top, members }
        })
        .collect();
    Ok((units, listed.skipped))
}

impl Unit {
    fn search(
        &self,
        store: &SessionStore,
        query: &Query,
        redactions: &Redactions,
        ended: &impl Fn() -> bool,
    ) -> (Option<Found>, Vec<Skipped>) {
        let mut lines = Vec::new();
        let mut unread = Vec::new();
        for member in &self.members {
            match member.search(store, query, redactions, ended) {
                Ok(matched) => lines.extend(matched),
                Err(Some(error)) => unread.push(Skipped {
                    id: member.id.clone(),
                    error,
                }),
                Err(None) => {}
            }
        }
        lines.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.seq.cmp(&a.seq)));
        let mut more = lines.len().saturating_sub(query.lines);
        lines.truncate(query.lines);
        let title = self.top.title.as_deref().filter(|_| {
            let since = query.since.as_deref();
            since.is_none_or(|since| self.top.updated_at.as_str() >= since)
        });
        let title = title.and_then(|title| query.words.around(&clean(title, redactions)));
        if let Some(text) = title {
            lines.insert(
                0,
                Line {
                    session: self.top.id.clone(),
                    kind: Kind::Title,
                    seq: None,
                    at: self.top.updated_at.clone(),
                    text,
                },
            );
            if lines.len() > query.lines {
                lines.pop();
                more += 1;
            }
        }
        let found = (!lines.is_empty()).then(|| Found {
            meta: self.top.clone(),
            lines,
            more,
        });
        (found, unread)
    }
}

impl Member {
    /// The lines of its log that match. `Err(None)` when there is nothing to tell: the
    /// session was deleted meanwhile, or the search is over.
    fn search(
        &self,
        store: &SessionStore,
        query: &Query,
        redactions: &Redactions,
        ended: &impl Fn() -> bool,
    ) -> Result<Vec<Line>, Option<StoreError>> {
        let path = store.dir(&self.id).map_err(Some)?.join(EVENTS_FILE);
        let mut lines = Vec::new();
        let read = visit_committed(&path, |_, bytes| {
            if ended() {
                return Err(Stopped::Cancelled);
            }
            if !is_searched(bytes) || !query.words.can_be_in(bytes) {
                return Ok(());
            }
            let event = match Logged::parse_line(bytes) {
                Ok(Logged::Known(event)) => event,
                Ok(_) => return Ok(()),
                Err(error) => return Err(Stopped::Damaged(error.to_string())),
            };
            lines.extend(self.matching(&event, query, redactions));
            Ok(())
        });
        let corrupt = |reason| {
            Some(StoreError::Corrupt {
                path: path.clone(),
                reason,
            })
        };
        match read {
            Ok(()) => Ok(lines),
            Err(LogReadError::Visitor(Stopped::Cancelled)) => Err(None),
            Err(LogReadError::Visitor(Stopped::Damaged(reason))) => Err(corrupt(reason)),
            Err(LogReadError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Err(None),
            Err(LogReadError::Io(source)) => Err(Some(StoreError::Io {
                path: path.clone(),
                source,
            })),
            Err(LogReadError::NewerLog {
                schema_version,
                written_by,
            }) => Err(Some(StoreError::NewerLog {
                schema_version,
                written_by,
            })),
            Err(LogReadError::Link(_)) => Err(corrupt("it is a link".to_owned())),
            Err(LogReadError::UnsupportedSchema { schema_version }) => Err(corrupt(format!(
                "unsupported event schema version {schema_version}"
            ))),
            Err(LogReadError::Corrupt { line, reason }) => {
                Err(corrupt(format!("line {line}: {reason}")))
            }
            Err(_) => Err(corrupt("it cannot be read".to_owned())),
        }
    }

    fn matching(&self, event: &Event, query: &Query, redactions: &Redactions) -> Option<Line> {
        let (seq, at) = (event.seq()?, event.ts()?);
        if seq <= self.copied || query.since.as_deref().is_some_and(|since| at < since) {
            return None;
        }
        let (kind, parts) = said(&event.payload)?;
        let parts: Vec<String> = parts.iter().map(|part| clean(part, redactions)).collect();
        Some(Line {
            session: self.id.clone(),
            kind,
            seq: Some(seq),
            at: at.to_owned(),
            text: query.words.around_any(&parts)?,
        })
    }
}

/// Whether `line` can be an event that holds what is searched, going by its type.
fn is_searched(line: &[u8]) -> bool {
    const TAG: &[u8] = b"\"type\":\"";
    let head = &line[..line.len().min(TYPE_WITHIN)];
    let Some(at) = head.windows(TAG.len()).position(|part| part == TAG) else {
        return true;
    };
    let tag = &line[at + TAG.len()..];
    let tag = &tag[..tag.iter().position(|byte| *byte == b'"').unwrap_or(0)];
    // What has no dot is the type of something within an event.
    !tag.contains(&b'.') || SEARCHED.contains(&tag)
}

/// What an event says, in the parts that are shown apart.
fn said(payload: &EventPayload) -> Option<(Kind, Vec<String>)> {
    match payload {
        EventPayload::UserMessage { content, typed, .. } => {
            let text = match typed {
                Some(typed) => typed.clone(),
                None => typed_in(&joined(content.iter().filter_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    _ => None,
                }))),
            };
            Some((Kind::Prompt, vec![text]))
        }
        EventPayload::ModelResponse { blocks, .. } => {
            let text = joined(blocks.iter().filter_map(|block| match block {
                AssistantBlock::Text(block) => Some(block.text.as_str()),
                _ => None,
            }));
            Some((Kind::Reply, vec![text]))
        }
        EventPayload::ToolStarted {
            command,
            description,
            ..
        } => Some((Kind::Command, vec![command.clone(), description.clone()])),
        EventPayload::ShellStarted { command, .. } => Some((Kind::Command, vec![command.clone()])),
        _ => None,
    }
}

fn joined<'a>(texts: impl Iterator<Item = &'a str>) -> String {
    texts.collect::<Vec<_>>().join("\n")
}

/// What was typed of a message whose log does not say: `text` without the files and the
/// skills that came with it, each skill as the `/name` it was asked for with.
fn typed_in(text: &str) -> String {
    let text = split_mentions(text).map_or_else(|| text.to_owned(), |(typed, _)| typed.into());
    let mut typed = String::new();
    let mut rest = text.as_str();
    while let Some((name, body)) = rest
        .strip_prefix("<skill name=\"")
        .and_then(|after| after.split_once("\">\n"))
    {
        let Some((_, after)) = body.split_once("\n</skill>") else {
            return text;
        };
        typed.push_str(&format!("/{name} "));
        rest = after.trim_start();
        rest = rest.strip_prefix("ARGUMENTS: ").unwrap_or(rest);
    }
    typed + rest
}

/// `text` on one line, without secrets and what a terminal would act on.
fn clean(text: &str, redactions: &Redactions) -> String {
    let text = redactions.sanitize(text);
    let text = display_safe(&text);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;
