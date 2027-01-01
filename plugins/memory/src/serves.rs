//! The notes, as another plugin has them: reflection, which learns from finished sessions.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    KeptMemory, Memories, MemoryBy, MemoryChange, MemoryEdit, MemoryMade, MemoryNeed,
    MemoryProblem, MemoryStore, MemoryWhat, SessionId, SessionMemory,
};

use crate::note::{ABOUT_CHARS, By, DETAILS_BYTES, Note, is_name, visible};
use crate::store::{Change, Entry, Key, Problem, Reflected, Scope, Store, Waiting};
use crate::{Memory, day};

pub(crate) struct Serves {
    pub(crate) memory: Arc<Memory>,
    /// Whether the owner decides about each change.
    pub(crate) approve: bool,
}

impl Serves {
    /// Run `work`, which waits for a lock and for the disk, where that holds up nothing.
    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Store) -> Result<T, MemoryProblem> + Send + 'static,
    ) -> Result<T, MemoryProblem> {
        let memory = Arc::clone(&self.memory);
        let done = tokio::task::spawn_blocking(move || {
            let done = work(&memory.store);
            memory.waiting.count(&memory.store);
            done
        });
        done.await
            .unwrap_or_else(|error| Err(MemoryProblem::Unreadable(error.to_string())))
    }
}

#[async_trait]
impl MemoryStore for Serves {
    async fn read(&self) -> Result<Memories, MemoryProblem> {
        self.with(|store| read(store).map_err(MemoryProblem::from))
            .await
    }

    async fn edit(&self, edit: MemoryEdit) -> Result<MemoryMade, MemoryProblem> {
        let asks = self.approve;
        self.with(move |store| {
            let name = &edit.change.name;
            if !is_name(name) {
                return Err(MemoryProblem::Invalid(format!("{name:?} is no name")));
            }
            let session = edit.session.to_string();
            let change = match &edit.change.what {
                MemoryWhat::Save { about, details } => {
                    Change::Save(noted(about, details, &session)?)
                }
                MemoryWhat::Remove { .. } => Change::Remove,
                _ => {
                    let no = "this change is not known here";
                    return Err(MemoryProblem::Invalid(no.to_owned()));
                }
            };
            store.reflect(&Reflected {
                name,
                change,
                seen: edit.seen.as_deref(),
                session,
                waits: match edit.waits {
                    Some(why) => Some(Some(visible(&why))),
                    None => asks.then_some(None),
                },
            })
        })
        .await
    }

    async fn undo(&self, name: &str) -> Result<(), MemoryProblem> {
        let key = Key::new(Scope::Project, name);
        self.with(move |store| store.undo_reflected(&key).map_err(MemoryProblem::from))
            .await
    }

    async fn at_start(&self, session: &SessionId) -> Result<Vec<SessionMemory>, MemoryProblem> {
        let session = session.clone();
        self.with(move |store| {
            let start = store.start(&session)?;
            let had = store.all()?.into_iter().filter(|entry| start.had(entry));
            let had = had.map(|Entry { key, .. }| {
                SessionMemory::new(key.name.clone())
                    .with_everywhere(key.scope == Scope::Everywhere)
                    .with_listed(start.listed(&key))
                    .with_opened(start.opened(&key))
            });
            Ok(had.collect())
        })
        .await
    }

    async fn needed(
        &self,
        session: &SessionId,
        needs: Vec<(String, bool, MemoryNeed)>,
    ) -> Result<(), MemoryProblem> {
        let session = session.clone();
        let needs: Vec<(Key, MemoryNeed)> = needs
            .into_iter()
            .map(|(name, everywhere, need)| {
                let scope = match everywhere {
                    true => Scope::Everywhere,
                    false => Scope::Project,
                };
                (Key::new(scope, name), need)
            })
            .collect();
        self.with(move |store| Ok(store.needed(&session, &needs)?))
            .await
    }

    async fn mark(&self, name: &str) -> Result<bool, MemoryProblem> {
        let key = Key::new(Scope::Project, name);
        self.with(move |store| Ok(store.mark_reflected(&key)?))
            .await
    }
}

/// The note that says `about`, whole or not at all.
fn noted(about: &str, details: &str, session: &str) -> Result<Note, MemoryProblem> {
    if about.trim().is_empty() || about.trim().chars().count() > ABOUT_CHARS {
        return Err(MemoryProblem::Invalid(format!(
            "its fact has to have 1 to {ABOUT_CHARS} characters"
        )));
    }
    if details.len() > DETAILS_BYTES {
        return Err(MemoryProblem::Invalid(format!(
            "its details have more than {DETAILS_BYTES} bytes"
        )));
    }
    Ok(Note {
        saved: Some(day::today().to_string()),
        session: Some(session.to_owned()),
        ..Note::new(about, details, By::Reflection)
    })
}

fn read(store: &Store) -> Result<Memories, Problem> {
    let entries = store.all()?;
    let waiting = store.waiting()?.into_iter();
    let waiting = waiting.map(|waiting| waits(waiting, &entries)).collect();
    let declined = store.declined()?.into_iter().map(|no| {
        let what = match no.removal {
            true => MemoryWhat::Remove { about: no.about },
            false => MemoryWhat::Save {
                about: no.about,
                details: no.details,
            },
        };
        MemoryChange::new(no.name, what)
    });
    let declined = declined.collect();
    let notes = entries.into_iter().map(kept).collect();
    Ok(Memories::new(notes)
        .with_waiting(waiting)
        .with_declined(declined))
}

fn kept(entry: Entry) -> KeptMemory {
    let Entry { key, note, .. } = entry;
    let by = match note.by {
        By::Owner => MemoryBy::Owner,
        By::Model => MemoryBy::Model,
        By::Reflection => MemoryBy::Reflection,
    };
    let digest = note.digest();
    KeptMemory::new(key.name, note.about, by, digest)
        .with_details(note.details)
        .with_everywhere(key.scope == Scope::Everywhere)
}

fn waits(waiting: Waiting, entries: &[Entry]) -> MemoryChange {
    let what = match waiting.change {
        Change::Save(note) => MemoryWhat::Save {
            about: note.about,
            details: note.details,
        },
        Change::Remove => {
            let there = entries.iter().find(|entry| entry.key == waiting.key);
            MemoryWhat::Remove {
                about: there.map_or_else(String::new, |entry| entry.note.about.clone()),
            }
        }
    };
    MemoryChange::new(waiting.key.name, what)
}

#[cfg(test)]
mod tests;
