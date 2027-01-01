//! The notes for the page of an app, which the owner reads and changes outside of a session.

use std::path::Path;

use servo_agent_plugin_sdk::protocol::rpc::{
    ChangeMemory, MemoryAuthor, MemoryTo, OwnMemories, OwnMemory, WaitingMemory,
};

use crate::note::{ABOUT_CHARS, By, DETAILS_BYTES, Note, is_name};
use crate::page::trouble;
use crate::shell::Memories;
use crate::store::{Change, Key, Problem, Scope, Store, Waiting};

/// `note` as the page has it, where `cwd` is the folder that its project was asked by.
fn own(key: &Key, note: &Note, cwd: Option<&Path>) -> OwnMemory {
    let by = match note.by {
        By::Owner => MemoryAuthor::Owner,
        By::Model => MemoryAuthor::Model,
        By::Reflection => MemoryAuthor::Reflection,
    };
    OwnMemory::new(&key.name, &note.about, by, note.digest())
        .with_cwd(cwd.map(Path::to_path_buf))
        .with_details(note.details.clone())
        .with_important(note.important.is())
        .with_saved(note.saved.clone())
        .with_session(note.session.clone())
}

fn author(by: By) -> MemoryAuthor {
    match by {
        By::Owner => MemoryAuthor::Owner,
        By::Model => MemoryAuthor::Model,
        By::Reflection => MemoryAuthor::Reflection,
    }
}

/// `waiting` as the page has it. `None` for the removal of a note that is gone.
fn waits(
    store: &Store,
    waiting: Waiting,
    cwd: Option<&Path>,
) -> Result<Option<WaitingMemory>, Problem> {
    let there = store.find(&waiting.key.name, Some(waiting.key.scope))?;
    let (note, removes) = match (&waiting.change, &there) {
        (Change::Save(note), _) => (note, false),
        (Change::Remove, Some(there)) => (&there.note, true),
        (Change::Remove, None) => return Ok(None),
    };
    let mut memory = own(&waiting.key, note, cwd).with_session(waiting.session.clone());
    memory.by = author(waiting.by);
    let replaces = there.as_ref().filter(|_| !removes);
    let replaces = replaces.map(|there| there.note.about.clone());
    Ok(Some(
        WaitingMemory::new(memory, waiting.at)
            .with_removes(removes)
            .with_replaces(replaces)
            .with_why(waiting.why),
    ))
}

impl Memories {
    fn of_scope(&self, scope: Scope, cwd: Option<&Path>) -> Result<OwnMemories, String> {
        let read = || {
            let mut waiting = Vec::new();
            for one in self.0.waiting()? {
                if one.key.scope == scope {
                    waiting.extend(waits(&self.0, one, cwd)?);
                }
            }
            let all = self.0.all()?.into_iter();
            let all = all.filter(|entry| entry.key.scope == scope);
            let memories = all.map(|entry| own(&entry.key, &entry.note, cwd));
            Ok(OwnMemories::new(waiting, memories.collect()))
        };
        read().map_err(|problem| trouble(&problem))
    }

    /// Those of the project alone, which was asked about as `cwd`.
    ///
    /// # Errors
    ///
    /// They could not be read.
    pub fn of_project(&self, cwd: &Path) -> Result<OwnMemories, String> {
        self.of_scope(Scope::Project, Some(cwd))
    }

    /// Those for every project.
    ///
    /// # Errors
    ///
    /// They could not be read.
    pub fn everywhere(&self) -> Result<OwnMemories, String> {
        self.of_scope(Scope::Everywhere, None)
    }

    /// Change one as the owner asks. `redact` takes the secrets that Servo knows out of a text.
    ///
    /// # Errors
    ///
    /// Nothing was changed, for the reason that it gives.
    pub fn change(
        &self,
        asked: &ChangeMemory,
        redact: &dyn Fn(&str) -> String,
    ) -> Result<(), String> {
        if !is_name(&asked.name) {
            return Err(trouble(&Problem::Unknown));
        }
        let scope = match asked.everywhere || asked.cwd.is_none() {
            true => Scope::Everywhere,
            false => Scope::Project,
        };
        let key = Key::new(scope, &asked.name);
        if let MemoryTo::Edit { about, details } = &asked.to {
            fits(about, details)?;
            let has_secret = |text: &str| redact(text) != text;
            if has_secret(about) || has_secret(details) {
                return Err("There is a password or a key in it, so it is not saved".to_owned());
            }
            let there = self.0.find(&asked.name, Some(scope));
            let there = there.map_err(|problem| trouble(&problem))?;
            // What the app shows of such a note is not all of it.
            if there.is_some_and(|it| has_secret(&it.note.about) || has_secret(&it.note.details)) {
                return Err(
                    "There is a password or a key in this memory. Edit it with /memory in a \
                     terminal, or remove it"
                        .to_owned(),
                );
            }
        }
        self.make(&key, asked).map_err(|problem| trouble(&problem))
    }

    fn make(&self, key: &Key, asked: &ChangeMemory) -> Result<(), Problem> {
        let store = &self.0;
        let settle = |approve| {
            let waiting = store.waits(key)?.ok_or(Problem::Changed(None))?;
            let says = match &waiting.change {
                Change::Save(note) => Some(note.digest()),
                Change::Remove => {
                    let there = store.find(&key.name, Some(key.scope))?;
                    there.map(|there| there.note.digest())
                }
            };
            match says == asked.seen {
                true => store.settle(&waiting, approve),
                false => Err(Problem::Changed(None)),
            }
        };
        let there = || {
            let there = store.find(&key.name, Some(key.scope))?;
            let there = there.ok_or(Problem::Unknown)?;
            match Some(there.note.digest()) == asked.seen {
                true => Ok(there),
                false => Err(Problem::Changed(Some(Box::new(there)))),
            }
        };
        // A removed one has nothing to be seen.
        let as_seen = || match (&asked.seen, store.find(&key.name, Some(key.scope))?) {
            (Some(_), Some(_)) => there().map(drop),
            _ => Ok(()),
        };
        match &asked.to {
            MemoryTo::Approve => settle(true),
            MemoryTo::Decline => settle(false),
            MemoryTo::Ask => store.unsettle(key),
            MemoryTo::Edit { about, details } => {
                let old = there()?.note;
                let new = Note::new(about, details, By::Owner);
                let note = Note {
                    about: new.about,
                    details: new.details,
                    by: By::Owner,
                    ..old
                };
                store
                    .change(key, &Change::Save(note), asked.seen.as_deref())
                    .map(drop)
            }
            MemoryTo::Remove => store.drop(key, &there()?.note.digest()),
            MemoryTo::Undo { learned: true } => store.undo_reflected(key),
            MemoryTo::Undo { .. } => {
                as_seen()?;
                store.undo(key)
            }
            MemoryTo::Mark { important } => {
                as_seen()?;
                store.mark(key, *important)
            }
            MemoryTo::Move => {
                there()?;
                store.shift(key).map(drop)
            }
            // One of a later Servo, which the message itself would have been refused for.
            _ => Err(Problem::Unknown),
        }
    }
}

/// Whether the owner's words can be a note.
fn fits(about: &str, details: &str) -> Result<(), String> {
    if about.trim().is_empty() {
        return Err("A memory needs a line that says the fact".to_owned());
    }
    if about.trim().chars().count() > ABOUT_CHARS {
        return Err(format!(
            "The line can have {ABOUT_CHARS} characters. Put the rest into the details"
        ));
    }
    if details.trim().len() > DETAILS_BYTES {
        return Err(format!("The details can have {} KB", DETAILS_BYTES / 1024));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
