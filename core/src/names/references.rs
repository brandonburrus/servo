//! The names in a message that a plugin reads, such as the resources of MCP servers.

use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use futures::FutureExt as _;
use futures::future::join_all;
use servo_agent_sdk::{Completions, Reference, ReferenceSource};

use super::Name;

/// How long a source may take to say what finishes a name. It answers from what it has,
/// and the person is typing.
const COMPLETING: Duration = Duration::from_millis(500);

/// How long one name may take to be read, before the message goes without it. Reading one
/// can start the server it is from.
const READING: Duration = Duration::from_secs(120);

/// The most one reference may hold, in bytes, as for a file.
pub(super) const LIMIT: usize = 256 * 1024;

/// What a name was read as, or why it was not.
pub(super) type Referred = Result<Reference, String>;

/// The sources of a session, shared by everything that asks it.
#[derive(Clone, Debug, Default)]
pub(crate) struct References(Arc<RwLock<Vec<Arc<dyn ReferenceSource>>>>);

impl References {
    /// Ask `sources` from here on.
    pub(crate) fn replace(&self, sources: Vec<Arc<dyn ReferenceSource>>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = sources;
    }

    fn sources(&self) -> Vec<Arc<dyn ReferenceSource>> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn claiming(&self, name: &str) -> Option<Arc<dyn ReferenceSource>> {
        self.sources()
            .into_iter()
            .find(|source| claims(source, name))
    }

    /// Put what the sources have for `typed` around `files`, the files that finish it.
    /// A name that a source claims is no file's.
    pub(crate) async fn complete(&self, typed: &str, files: Completions) -> Completions {
        let sources = self.sources();
        if sources.is_empty() {
            return files;
        }
        let claimed = sources.iter().any(|source| claims(source, typed));
        let mut answer = match claimed {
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
        // The few that match come before the many: a workspace has more files that hold a
        // word than servers have resources, and a list that is full of files has no room.
        // Before anything is typed the files are what is asked for.
        match typed.is_empty() {
            true => answer.rows.extend(found),
            false => {
                found.append(&mut answer.rows);
                answer.rows = found;
            }
        }
        answer.rows = super::index::bounded(answer.rows);
        answer
    }

    /// Read those of the names `expand` holds in `text` that a source claims, each in its
    /// place.
    pub(crate) async fn read(&self, text: &str, expand: &[Range<usize>]) -> Vec<Option<Referred>> {
        let names = expand.iter().map(|range| async move {
            let name = Name::at(text, range)?;
            let mut last = None;
            for path in name.paths {
                let Some(source) = self.claiming(path) else {
                    continue;
                };
                let read = AssertUnwindSafe(source.resolve(path)).catch_unwind();
                let read = match tokio::time::timeout(READING, read).await {
                    Ok(Ok(Ok(reference))) => return Some(checked(reference)),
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

/// Whether `source` claims `name`. One that panics claims nothing.
fn claims(source: &Arc<dyn ReferenceSource>, name: &str) -> bool {
    std::panic::catch_unwind(AssertUnwindSafe(|| source.claims(name))).unwrap_or_default()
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
    Ok(reference)
}
