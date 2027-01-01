//! The notes for `servo memory`, which the owner runs in a shell.

use serde::Serialize;
use servo_agent_plugin_sdk::HostContext;

use crate::command::{found_lines, search, whole};
use crate::note::{By, Important, is_name};
use crate::page::trouble;
use crate::store::{Entry, Scope, Store};

/// One memory, as a listing has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Listed {
    pub name: String,
    /// The one line that says the fact.
    pub about: String,
    /// What there is to say beyond that. It can be empty.
    pub details: String,
    /// Whether it is for every project, or only for this one.
    pub everywhere: bool,
    pub important: bool,
    /// `owner`, `model`, or `reflection`.
    pub by: &'static str,
    /// The day it was saved, when its file says that.
    pub saved: Option<String>,
    /// The session it came from.
    pub session: Option<String>,
    pub branch: Option<String>,
}

impl From<Entry> for Listed {
    fn from(entry: Entry) -> Self {
        let note = entry.note;
        Self {
            name: entry.key.name,
            about: note.about,
            details: note.details,
            everywhere: entry.key.scope == Scope::Everywhere,
            important: matches!(note.important, Important::Owner | Important::Reflection),
            by: match note.by {
                By::Owner => "owner",
                By::Model => "model",
                By::Reflection => "reflection",
            },
            saved: note.saved,
            session: note.session,
            branch: note.branch,
        }
    }
}

/// The memories of one project, and those for every project.
///
/// Each call says in words what went wrong.
#[derive(Clone, Debug)]
pub struct Memories(pub(crate) Store);

impl Memories {
    /// Those of the project in `host`. `None` when the owner did not trust it, or without a
    /// Servo home.
    #[must_use]
    pub fn open(host: &HostContext) -> Option<Self> {
        let home = host.servo_home().filter(|_| !host.project_refused())?;
        Some(Self(Store::new(home, host.project_identity())))
    }

    /// All of them, the project's first.
    ///
    /// # Errors
    ///
    /// They could not be read. So it is for the others.
    pub fn list(&self) -> Result<Vec<Listed>, String> {
        let all = self.0.all().map_err(|problem| trouble(&problem))?;
        Ok(all.into_iter().map(Listed::from).collect())
    }

    /// How many changes wait for the owner.
    pub fn waiting(&self) -> Result<usize, String> {
        let waiting = self.0.waiting().map_err(|problem| trouble(&problem))?;
        Ok(waiting.len())
    }

    /// Those that have `text` anywhere, and the same as lines to print.
    pub fn search(&self, text: &str) -> Result<(Vec<Listed>, String), String> {
        let all = self.0.all().map_err(|problem| trouble(&problem))?;
        let found = search(all, text);
        let lines = found_lines(&found, text);
        Ok((found.into_iter().map(Listed::from).collect(), lines))
    }

    fn find(&self, name: &str, everywhere: bool) -> Result<Option<Entry>, String> {
        if !is_name(name) {
            return Ok(None);
        }
        let scope = everywhere.then_some(Scope::Everywhere);
        self.0
            .find(name, scope)
            .map_err(|problem| trouble(&problem))
    }

    /// The memory `name`, and the same as text to print. The project's comes first, unless
    /// only the one for every project is meant.
    pub fn show(&self, name: &str, everywhere: bool) -> Result<Option<(Listed, String)>, String> {
        let entry = self.find(name, everywhere)?;
        Ok(entry.map(|entry| {
            let waits = matches!(self.0.waits(&entry.key), Ok(Some(_)));
            let text = whole(&entry, waits);
            (Listed::from(entry), text)
        }))
    }

    /// Remove the memory `name`, whoever wrote it. `/memory` can bring it back.
    pub fn remove(&self, name: &str, everywhere: bool) -> Result<Option<Listed>, String> {
        let Some(entry) = self.find(name, everywhere)? else {
            return Ok(None);
        };
        let seen = entry.note.digest();
        self.0
            .drop(&entry.key, &seen)
            .map_err(|problem| trouble(&problem))?;
        Ok(Some(Listed::from(entry)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::Note;
    use crate::store::{Change, Key};

    #[test]
    fn the_owner_reads_and_removes_memories_in_a_shell() {
        let home = tempfile::tempdir().unwrap();
        let host = HostContext::default().with_servo_home(home.path());
        assert!(Memories::open(&HostContext::default()).is_none());
        assert!(Memories::open(&host.clone().with_refused_project()).is_none());
        let memories = Memories::open(&host.with_project("/work/shop", false)).unwrap();
        for (scope, about) in [(Scope::Project, "Here"), (Scope::Everywhere, "Everywhere")] {
            let note = Note::new(about, "why", By::Model);
            let key = Key::new(scope, "a");
            memories.0.change(&key, &Change::Save(note), None).unwrap();
        }
        let listed = memories.list().unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!((listed[0].everywhere, listed[0].by), (false, "model"));
        let (found, lines) = memories.search("WHY").unwrap();
        assert_eq!(found, listed);
        assert_eq!(lines, "- a: Here\n    why\n- a: Everywhere\n    why\n");
        let about = |everywhere| memories.show("a", everywhere).unwrap().unwrap().1;
        assert_eq!(about(false), "a: Here\nBy the model.\n\nwhy\n");
        assert_eq!(
            about(true),
            "a: Everywhere\nBy the model, for every project.\n\nwhy\n"
        );
        assert_eq!(memories.show("../a", false).unwrap(), None);
        assert_eq!(memories.remove("a", false).unwrap().unwrap().about, "Here");
        assert_eq!(
            memories.remove("a", false).unwrap().unwrap().about,
            "Everywhere"
        );
        assert_eq!(memories.remove("a", false).unwrap(), None);
    }
}
