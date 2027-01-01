//! What one session has seen of the notes, and what it did to them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::{
    CallId, MemoryDid, MemoryTouch, OutputAnnotation, SessionId, SessionOps, memory_annotation,
};

use crate::files;
use crate::remind::{EVERY, MOST};
use crate::store::{Entry, Key, Scope};

/// The most notes that a session changes.
pub(crate) const MOST_CHANGES: usize = 20;

pub(crate) const FILE: &str = "session.json";

/// One thing that a call did.
#[derive(Clone, Debug)]
struct Touch {
    did: MemoryDid,
    waits: bool,
    key: Key,
    about: String,
}

/// What is kept in the folder of the session, where no command can write.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Kept {
    /// How many notes it changed.
    changed: usize,
    /// The digest of each note as this session saw it last.
    seen: BTreeMap<String, String>,
    /// The requests to the model since the start, a save, or a reminder.
    #[serde(default)]
    requests: usize,
    /// How many reminders it had.
    #[serde(default)]
    reminded: usize,
    #[serde(default, flatten)]
    start: Start,
}

/// What reflection has to know to tell whether the session needed a note.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Start {
    /// The start of the digest of every note that there was when the session began.
    there: Option<BTreeMap<String, String>>,
    /// Those that it was told of.
    listed: BTreeSet<String>,
    /// Those that the model read.
    opened: BTreeSet<String>,
}

/// As much of a digest as tells the texts of one note apart.
const DIGEST: usize = 16;

fn short(entry: &Entry) -> String {
    entry.note.digest().chars().take(DIGEST).collect()
}

impl Start {
    /// What was kept of a session in `file`, which may be another one than those served here.
    pub(crate) fn read(file: &Path) -> std::io::Result<Self> {
        let text = files::read(file)?.unwrap_or_default();
        let kept: Kept = serde_json::from_str(&text).unwrap_or_default();
        Ok(kept.start)
    }

    /// Whether `entry` was there and said the same.
    pub(crate) fn had(&self, entry: &Entry) -> bool {
        let there = self.there.as_ref();
        there.and_then(|there| there.get(&entry.key.id())) == Some(&short(entry))
    }

    pub(crate) fn listed(&self, key: &Key) -> bool {
        self.listed.contains(&key.id())
    }

    pub(crate) fn opened(&self, key: &Key) -> bool {
        self.opened.contains(&key.id())
    }
}

#[derive(Debug, Default)]
struct Session {
    kept: Kept,
    calls: HashMap<CallId, Vec<Touch>>,
}

/// The sessions that this plugin serves. A child has the plugin of its own build, but the
/// host may hand one to several.
#[derive(Debug, Default)]
pub(crate) struct Sessions(Mutex<HashMap<SessionId, Session>>);

impl Sessions {
    fn all(&self) -> MutexGuard<'_, HashMap<SessionId, Session>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with<R>(&self, session: &dyn SessionOps, f: impl FnOnce(&mut Session) -> R) -> R {
        let mut all = self.all();
        let state = all.entry(session.id()).or_insert_with(|| {
            let text = file(session).and_then(|file| files::read(&file).ok().flatten());
            let kept = text.and_then(|text| serde_json::from_str(&text).ok());
            Session {
                kept: kept.unwrap_or_default(),
                calls: HashMap::new(),
            }
        });
        f(state)
    }

    /// Change what is kept, and write it down. A session with no folder has it in memory only.
    fn keep(&self, session: &dyn SessionOps, f: impl FnOnce(&mut Kept)) {
        self.with(session, |state| {
            f(&mut state.kept);
            if let Some(file) = file(session)
                && let Ok(text) = serde_json::to_string(&state.kept)
                && let Some(folder) = file.parent()
            {
                let _ = files::private_dir(folder).and_then(|()| files::write(&file, &text));
            }
        });
    }

    /// The session saw what `entries` say now.
    pub(crate) fn saw<'a>(
        &self,
        session: &dyn SessionOps,
        entries: impl IntoIterator<Item = &'a Entry>,
    ) {
        self.keep(session, |kept| {
            for entry in entries {
                kept.seen.insert(entry.key.id(), entry.note.digest());
            }
        });
    }

    /// The session was told of `listed` when there were `entries`. After a compaction it is
    /// told again, and what there was at its start stays.
    pub(crate) fn started(&self, session: &dyn SessionOps, entries: &[Entry], listed: &[&Entry]) {
        self.keep(session, |kept| {
            for entry in listed {
                kept.seen.insert(entry.key.id(), entry.note.digest());
                kept.start.listed.insert(entry.key.id());
            }
            kept.start.there.get_or_insert_with(|| {
                let there = entries.iter().map(|entry| (entry.key.id(), short(entry)));
                there.collect()
            });
        });
    }

    /// The model read `entries`.
    pub(crate) fn opened(&self, session: &dyn SessionOps, entries: &[Entry]) {
        self.keep(session, |kept| {
            for entry in entries {
                kept.seen.insert(entry.key.id(), entry.note.digest());
                kept.start.opened.insert(entry.key.id());
            }
        });
    }

    pub(crate) fn has_seen(&self, session: &dyn SessionOps, entry: &Entry) -> bool {
        self.with(session, |state| {
            state.kept.seen.get(&entry.key.id()) == Some(&entry.note.digest())
        })
    }

    pub(crate) fn changes(&self, session: &dyn SessionOps) -> usize {
        self.with(session, |state| state.kept.changed)
    }

    pub(crate) fn count_change(&self, session: &dyn SessionOps) {
        self.keep(session, |kept| {
            kept.changed += 1;
            kept.requests = 0;
        });
    }

    /// The model was asked once more. It is written down only until a reminder is due, which
    /// is a few small writes in a session.
    pub(crate) fn asked(&self, session: &dyn SessionOps) {
        let due = self.with(session, |state| {
            state.kept.requests >= EVERY || state.kept.reminded >= MOST
        });
        if !due {
            self.keep(session, |kept| kept.requests += 1);
        }
    }

    /// Whether a reminder is due.
    pub(crate) fn reminds(&self, session: &dyn SessionOps) -> bool {
        self.with(session, |state| {
            state.kept.requests >= EVERY && state.kept.reminded < MOST
        })
    }

    /// The model was given the reminder.
    pub(crate) fn reminded(&self, session: &dyn SessionOps) {
        self.keep(session, |kept| {
            kept.requests = 0;
            kept.reminded += 1;
        });
    }

    /// Note what the call `call` did, for its result in the log.
    pub(crate) fn did(
        &self,
        session: &dyn SessionOps,
        call: Option<&CallId>,
        did: (MemoryDid, bool),
        key: &Key,
        about: &str,
    ) {
        let Some(call) = call else {
            return;
        };
        let (did, waits) = did;
        self.with(session, |state| {
            let touches = state.calls.entry(call.clone()).or_default();
            // Reading a note twice, or one that it just saved, says nothing new.
            let known = touches.iter().any(|touch| touch.key == *key);
            if did != MemoryDid::Loaded || !known {
                touches.push(Touch {
                    did,
                    waits,
                    key: key.clone(),
                    about: about.to_owned(),
                });
            }
        });
    }

    /// What the call did to the notes, when it did anything.
    pub(crate) fn take(&self, session: &dyn SessionOps, call: &CallId) -> Option<OutputAnnotation> {
        let touches = self.with(session, |state| state.calls.remove(call))?;
        let touches: Vec<MemoryTouch> = touches
            .into_iter()
            .map(|touch| {
                MemoryTouch::new(touch.did, touch.key.name, touch.about)
                    .waiting(touch.waits)
                    .everywhere(touch.key.scope == Scope::Everywhere)
            })
            .collect();
        Some(memory_annotation(&touches))
    }
}

fn file(session: &dyn SessionOps) -> Option<PathBuf> {
    session.plugin_dir(crate::ID).map(|dir| dir.join(FILE))
}
