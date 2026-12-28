//! The names in a message that a plugin has, such as those of agents, of the resources of MCP
//! servers, and of issues.

use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use futures::FutureExt as _;
use futures::future::join_all;
use servo_agent_sdk::{
    CompletionKind, Completions, LineName, NameNote, NameSign, NameSource, NamedLine, Reference,
    SessionOps,
};

use super::Name;

/// How long a source may take to say what finishes a name. It answers from what it has,
/// and the person is typing.
const COMPLETING: Duration = Duration::from_millis(500);

/// How long one name may take to be read, before the message goes without it. Reading one
/// can start the server it is from.
const READING: Duration = Duration::from_secs(120);

/// How long all the numbers of one message may take together: they are asked for at once,
/// and the turn waits.
const RESOLVING: Duration = Duration::from_secs(10);

/// How many numbers one message may name.
const NUMBERS: usize = 10;

/// Why any more of them are not read.
pub(super) const TOO_MANY: &str = "a line names at most 10 references";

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

    /// Those whose names begin with `sign`.
    fn signed(&self, sign: NameSign) -> impl Iterator<Item = Arc<dyn NameSource>> {
        let sources = self.sources().into_iter();
        sources.filter(move |source| source.sign() == sign)
    }

    fn holding(&self, sign: NameSign, name: &str, quoted: bool) -> Option<Arc<dyn NameSource>> {
        self.signed(sign).find(|source| holds(source, name, quoted))
    }

    /// The names in `text` that sources hold, for each source that has any.
    fn named(&self, text: &str, expand: &[Range<usize>]) -> Vec<(Arc<dyn NameSource>, NamedLine)> {
        let mut lines: Vec<(Arc<dyn NameSource>, NamedLine)> = Vec::new();
        for range in expand {
            let Some(name) = Name::at(text, range) else {
                continue;
            };
            let held = name.paths.iter().find_map(|path| {
                let source = self.holding(name.sign, path, name.quoted)?;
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
    ) -> Vec<NameNote> {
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

    /// Put what the sources have for `typed` around `files`, the files that finish it.
    /// A name that a source holds is no file's.
    pub(crate) async fn complete(&self, typed: &str, files: Completions) -> Completions {
        let sources: Vec<_> = self.signed(NameSign::At).collect();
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

    /// What the sources have for `typed` after a `#`. With none that names anything here there
    /// is no list.
    pub(crate) async fn complete_reference(&self, typed: &str) -> Completions {
        let sources: Vec<_> = self.signed(NameSign::Hash).collect();
        let asked = sources.iter().map(|source| {
            let rows = AssertUnwindSafe(source.complete(typed)).catch_unwind();
            tokio::time::timeout(COMPLETING, rows)
        });
        let mut answer = Completions::default().with_absent(true);
        for offered in join_all(asked).await {
            let offered = match offered {
                Ok(Ok(offered)) => offered,
                Ok(Err(_)) => continue,
                Err(_) => Completions::default().with_reading(true),
            };
            if offered.absent {
                continue;
            }
            answer.absent = false;
            answer.reading |= offered.reading;
            answer.problem = answer.problem.or(offered.problem);
            answer.rows.extend(offered.rows);
        }
        answer.rows = super::index::bounded(answer.rows);
        answer
    }

    /// Read those of the names `expand` holds in `text` that a source holds, each in its
    /// place. A number is asked for once, however often it is named.
    pub(crate) async fn read(&self, text: &str, expand: &[Range<usize>]) -> Vec<Option<Referred>> {
        let mut numbers: Vec<&str> = Vec::new();
        let names = expand.iter().map(|range| {
            let name = Name::at(text, range);
            let number = name.as_ref().filter(|name| name.sign == NameSign::Hash);
            if let Some(number) = number.map(|name| name.paths[0])
                && !numbers.contains(&number)
            {
                numbers.push(number);
            }
            name
        });
        let names: Vec<Option<Name<'_>>> = names.collect();
        let asked = numbers.iter().take(NUMBERS);
        let asked = asked.map(|number| self.read_one(NameSign::Hash, number, false));
        let paths = names.iter().map(|name| async move {
            let name = name.as_ref().filter(|name| name.sign == NameSign::At)?;
            let mut last = None;
            for path in &name.paths {
                match self.read_one(name.sign, path, name.quoted).await {
                    // The spelling with its punctuation is tried first, and says less than
                    // the one without it.
                    Some(Err(why)) => last = Some(Err(why)),
                    Some(read) => return Some(read),
                    None => {}
                }
            }
            last
        });
        let (asked, mut read) = tokio::join!(join_all(asked), join_all(paths));
        // Where one of them names nothing, none does, and too many are only words.
        let names_any = asked
            .iter()
            .any(|read| !matches!(read, None | Some(Ok(None))));
        for (name, read) in names.iter().zip(&mut read) {
            let Some(name) = name.as_ref().filter(|name| name.sign == NameSign::Hash) else {
                continue;
            };
            let at = numbers.iter().position(|number| *number == name.paths[0]);
            *read = match at.and_then(|at| asked.get(at)) {
                Some(read) => read.clone(),
                None => names_any.then(|| Err(TOO_MANY.to_owned())),
            };
        }
        read
    }

    /// What the source that holds `name` reads it as, if one does.
    async fn read_one(&self, sign: NameSign, name: &str, quoted: bool) -> Option<Referred> {
        let source = self.holding(sign, name, quoted)?;
        let limit = match sign {
            NameSign::Hash => RESOLVING,
            _ => READING,
        };
        let read = AssertUnwindSafe(source.resolve(name)).catch_unwind();
        Some(match tokio::time::timeout(limit, read).await {
            Ok(Ok(Ok(None))) => Ok(None),
            Ok(Ok(Ok(Some(reference)))) => checked(reference),
            Ok(Ok(Err(error))) => Err(crate::permissions::plain_error(&error)),
            Ok(Err(_)) => Err(format!("the {} plugin failed to read it", source.id())),
            Err(_) if sign == NameSign::Hash => Err("timed out".to_owned()),
            Err(_) => Err(format!("reading it took over {} seconds", limit.as_secs())),
        })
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
