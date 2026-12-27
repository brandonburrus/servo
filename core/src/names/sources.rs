//! The names in a message that a plugin has, such as those of agents and of the resources of
//! MCP servers.

use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use futures::FutureExt as _;
use futures::future::join_all;
use servo_agent_sdk::{
    CompletionKind, Completions, DirectLine, Error, LineName, NameSource, NamedLine, Reference,
    Result, SessionOps,
};

use super::Name;

/// How long a source may take to say what finishes a name. It answers from what it has,
/// and the person is typing.
const COMPLETING: Duration = Duration::from_millis(500);

/// How long one name may take to be read, before the message goes without it. Reading one
/// can start the server it is from.
const READING: Duration = Duration::from_secs(120);

/// How long a source may take to say what the model has to know about its names.
const NOTING: Duration = Duration::from_secs(5);

/// The most one reference may hold, in bytes, as for a file.
pub(super) const LIMIT: usize = 256 * 1024;

/// What a name was read as, or why it was not.
/// There is nothing to read in one that is only a name.
pub(super) type Referred = std::result::Result<Option<Reference>, String>;

/// The sources of a session, shared by everything that asks it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sources(Arc<RwLock<Vec<Arc<dyn NameSource>>>>);

impl Sources {
    /// Ask `sources` from here on.
    pub(crate) fn replace(&self, sources: Vec<Arc<dyn NameSource>>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = sources;
    }

    fn sources(&self) -> Vec<Arc<dyn NameSource>> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn holding(&self, name: &str, quoted: bool) -> Option<Arc<dyn NameSource>> {
        self.sources()
            .into_iter()
            .find(|source| holds(source, name, quoted))
    }

    /// The names in `text` that sources hold, for each source that has any.
    fn named(&self, text: &str, expand: &[Range<usize>]) -> Vec<(Arc<dyn NameSource>, NamedLine)> {
        let mut lines: Vec<(Arc<dyn NameSource>, NamedLine)> = Vec::new();
        for range in expand {
            let Some(name) = Name::at(text, range) else {
                continue;
            };
            let held = name.paths.iter().find_map(|path| {
                let source = self.holding(path, name.quoted)?;
                Some((source, LineName::new(*path, range.clone())))
            });
            let Some((source, name)) = held else {
                continue;
            };
            match lines
                .iter_mut()
                .find(|(other, _)| Arc::ptr_eq(other, &source))
            {
                Some((_, line)) => line.names.push(name),
                None => lines.push((source, NamedLine::new(text, vec![name]))),
            }
        }
        lines
    }

    /// What the sources of the names in `text` have to tell the model about them.
    pub(crate) async fn notes(
        &self,
        text: &str,
        expand: &[Range<usize>],
        session: Option<Arc<dyn SessionOps>>,
    ) -> Vec<String> {
        let Some(session) = session else {
            return Vec::new();
        };
        let lines = self.named(text, expand);
        let asked = lines.iter().map(|(source, line)| {
            let note = AssertUnwindSafe(source.note(line, Arc::clone(&session))).catch_unwind();
            tokio::time::timeout(NOTING, note)
        });
        let notes = join_all(asked).await.into_iter();
        notes.filter_map(|note| note.ok()?.ok()?).collect()
    }

    /// Give a line to the source that holds the name it starts with.
    pub(crate) async fn direct(
        &self,
        text: &str,
        expand: &[Range<usize>],
        files: bool,
        session: Arc<dyn SessionOps>,
    ) -> Result<Option<DirectLine>> {
        let taken = self.named(text, expand).into_iter().find(|(_, line)| {
            let first = line.names.first();
            first.is_some_and(|name| text[..name.range.start].trim().is_empty())
        });
        let Some((source, line)) = taken else {
            return Ok(None);
        };
        let line = line.with_files(files);
        AssertUnwindSafe(source.direct(&line, session))
            .catch_unwind()
            .await
            .unwrap_or_else(|_| {
                Err(Error::Other(format!(
                    "the {} plugin failed to take the line",
                    source.id()
                )))
            })
    }

    /// Put what the sources have for `typed` around `files`, the files that finish it.
    /// A name that a source holds is no file's.
    pub(crate) async fn complete(&self, typed: &str, files: Completions) -> Completions {
        let sources = self.sources();
        if sources.is_empty() {
            return files;
        }
        let held = sources.iter().any(|source| holds(source, typed, false));
        let mut answer = match held {
            true => Completions::default(),
            false => files,
        };
        let asked = sources.iter().map(|source| {
            let rows = AssertUnwindSafe(source.complete(typed)).catch_unwind();
            tokio::time::timeout(COMPLETING, rows)
        });
        let mut found = Vec::new();
        for offered in join_all(asked).await {
            // One that is late may have them ready the next time.
            let offered = match offered {
                Ok(offered) => offered.unwrap_or_default(),
                Err(_) => Completions::default().with_reading(true),
            };
            answer.reading |= offered.reading;
            found.extend(offered.rows);
        }
        let (agents, mut found): (Vec<_>, Vec<_>) = found
            .into_iter()
            .partition(|row| row.kind == Some(CompletionKind::Agent));
        // The few that match come before the many: a workspace has more files that hold a
        // word than servers have resources, and a list that is full of files has no room.
        // Before anything is typed the files are what is asked for, but for the agents, which
        // are fewer still.
        match typed.is_empty() {
            true => answer.rows.extend(found),
            false => {
                found.append(&mut answer.rows);
                answer.rows = found;
            }
        }
        answer.rows.splice(0..0, agents);
        answer.rows = super::index::bounded(answer.rows);
        answer
    }

    /// Read those of the names `expand` holds in `text` that a source holds, each in its
    /// place.
    pub(crate) async fn read(&self, text: &str, expand: &[Range<usize>]) -> Vec<Option<Referred>> {
        let names = expand.iter().map(|range| async move {
            let name = Name::at(text, range)?;
            let mut last = None;
            for path in name.paths {
                let Some(source) = self.holding(path, name.quoted) else {
                    continue;
                };
                let read = AssertUnwindSafe(source.resolve(path)).catch_unwind();
                let read = match tokio::time::timeout(READING, read).await {
                    Ok(Ok(Ok(None))) => return Some(Ok(None)),
                    Ok(Ok(Ok(Some(reference)))) => return Some(checked(reference)),
                    Ok(Ok(Err(error))) => crate::permissions::plain_error(&error),
                    Ok(Err(_)) => format!("the {} plugin failed to read it", source.id()),
                    Err(_) => format!("reading it took over {} seconds", READING.as_secs()),
                };
                // The spelling with its punctuation is tried first, and says less than
                // the one without it.
                last = Some(Err(read));
            }
            last
        });
        join_all(names).await
    }
}

/// Whether `source` holds `name`. One that panics holds nothing.
fn holds(source: &Arc<dyn NameSource>, name: &str, quoted: bool) -> bool {
    std::panic::catch_unwind(AssertUnwindSafe(|| source.holds(name, quoted))).unwrap_or_default()
}

fn checked(reference: Reference) -> Referred {
    let bytes = reference.body.as_ref().map_or(0, String::len);
    if bytes > LIMIT {
        return Err(format!(
            "it is {} KiB and a mention reads at most {} KiB",
            bytes.div_ceil(1024),
            LIMIT / 1024
        ));
    }
    Ok(Some(reference))
}
