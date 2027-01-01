//! What is written down: what was spent today, in the plugin's folder, and
//! what came of a session, in the folder of that session. It goes when the session is deleted,
//! and what the owner said in it with it.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::files::FileLock;
use servo_agent_plugin_sdk::{PLUGIN_STATE_DIR, SESSIONS_DIR, SessionId};

use crate::files;
use crate::suggest::Offered;

const STATE_FILE: &str = "state.json";
const LOCK_FILE: &str = ".lock";
const PASSES_FILE: &str = "passes.json";

/// How long it is kept when a project was looked at, in seconds. That is longer than there can
/// be between two looks.
const REMEMBERED: i64 = 2 * 24 * 60 * 60;

/// The most passes that are kept of one session.
const PASSES: usize = 10;

/// What does not belong to one session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    /// The day that `micros` is of, in UTC.
    day: String,
    /// What was spent on that day, with the most that a request which is out can cost.
    micros: u64,
    /// When each project was last looked at for sessions to read, in seconds since the epoch.
    looked: BTreeMap<String, i64>,
}

/// What a lesson rests on, as the owner reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Shown {
    /// What they typed.
    Said(Vec<String>),
    Ran {
        failed: String,
        passed: String,
    },
    /// What the model said about itself.
    Reply(String),
    /// Work of several steps that they directed by hand.
    Directed {
        what: String,
        /// When, in seconds since the epoch. The last one is that of `said`.
        days: Vec<i64>,
        /// What they typed the last time.
        said: Vec<String>,
        /// How many agents were told what to do then.
        agents: usize,
    },
    /// They had to say something again that was written down.
    Again {
        rule: String,
        /// The file that says it and since when, or `None` for a memory.
        file: Option<String>,
        since: Option<i64>,
        /// When they said it again.
        on: i64,
        /// The command that went against it.
        ran: String,
        said: Vec<String>,
    },
    /// A question of the model that they said yes to.
    Agreed {
        asked: String,
        said: Vec<String>,
    },
    /// A helper that they asked for and described each time.
    Asked {
        what: String,
        /// As in `Directed`.
        days: Vec<i64>,
        said: Vec<String>,
    },
    /// A job that the model did more than once.
    Job {
        what: String,
        /// As in `Directed`.
        days: Vec<i64>,
        /// What ran the last time.
        commands: Vec<String>,
    },
}

/// What became of a lesson.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Did {
    Made,
    Waits,
    /// Too many wait already, so it is tried again.
    NoRoom,
    /// It speaks against a note that the owner wrote.
    Theirs,
}

/// One lesson, and the change to a memory that it led to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Outcome {
    /// The memory.
    pub(crate) name: String,
    pub(crate) about: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) details: String,
    /// What the memory said before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) was: Option<String>,
    /// Whether the memory was removed. `about` is then what it said.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) removed: bool,
    /// The digest of the memory that was there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) seen: Option<String>,
    pub(crate) did: Did,
    /// Why it waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) why: Option<String>,
    pub(crate) from: Shown,
    /// Whether the owner typed that forgetting it is costly.
    #[serde(skip)]
    pub(crate) costly: bool,
    /// Whether everybody who works in the project needs it.
    #[serde(skip)]
    pub(crate) everybody: bool,
    /// The command that the owner forbids, or with `false` wants to be asked about.
    #[serde(skip)]
    pub(crate) stops: Option<(String, bool)>,
    /// The command that the owner wants to run each time.
    #[serde(skip)]
    pub(crate) runs: Option<String>,
}

/// One time that a session was read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pass {
    /// In seconds since the epoch.
    pub(crate) at: i64,
    pub(crate) model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cost_micros: Option<u64>,
    pub(crate) outcomes: Vec<Outcome>,
    /// What it suggested.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) offered: Vec<Offered>,
    /// The memory that it marked as important.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) marked: Option<String>,
    /// Why others were dropped, one line for each reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) dropped: Vec<String>,
}

/// What is known of one session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct About {
    /// When something last happened in it, as it was when it was last looked at.
    pub(crate) seen: String,
    /// The number of the last event that was read then.
    pub(crate) until: u64,
    /// How often a model gave no use for it since `seen`, without a pass.
    pub(crate) tries: u32,
    /// Every time that it was read, the latest last.
    pub(crate) passes: Vec<Pass>,
}

pub(crate) fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| {
        i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
    })
}

fn today() -> String {
    let now = jiff::Timestamp::now().to_zoned_datetime(TimeZone::UTC);
    now.date().to_string()
}

/// Where it is all kept, under the Servo home.
#[derive(Clone, Debug)]
pub(crate) struct Kept {
    home: PathBuf,
}

impl Kept {
    pub(crate) fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
        }
    }

    pub(crate) fn folder(&self) -> PathBuf {
        self.home.join(PLUGIN_STATE_DIR).join(crate::ID)
    }

    /// The one pass that runs on this machine holds this. `None` while another does.
    pub(crate) fn lock(&self) -> io::Result<Option<FileLock>> {
        files::private_dir(&self.folder())?;
        files::lock(&self.folder().join(LOCK_FILE))
    }

    fn state(&self) -> io::Result<State> {
        let mut state: State = files::read(&self.folder().join(STATE_FILE))?.unwrap_or_default();
        let today = today();
        if state.day != today {
            (state.day, state.micros) = (today, 0);
        }
        Ok(state)
    }

    /// Change what is kept. Only who has the lock calls this.
    fn put(&self, change: impl FnOnce(&mut State)) -> io::Result<()> {
        files::private_dir(&self.folder())?;
        let mut state = self.state()?;
        change(&mut state);
        files::write(&self.folder().join(STATE_FILE), &state)
    }

    /// Count `more` toward the day, and take back `less` that it did not cost after all.
    pub(crate) fn spend(&self, more: u64, less: u64) -> io::Result<()> {
        self.put(|state| {
            state.micros = state.micros.saturating_add(more).saturating_sub(less);
        })
    }

    /// When `project` was last looked at. 0 when it was not, or nothing can say it.
    pub(crate) fn looked(&self, project: &str) -> i64 {
        let state = self.state().unwrap_or_default();
        state.looked.get(project).copied().unwrap_or(0)
    }

    /// `project` is looked at now.
    pub(crate) fn look(&self, project: &str) -> io::Result<()> {
        self.put(|state| {
            let now = now();
            state.looked.retain(|_, at| now - *at < REMEMBERED);
            state.looked.insert(project.to_owned(), now);
        })
    }

    pub(crate) fn spent(&self) -> io::Result<u64> {
        Ok(self.state()?.micros)
    }

    /// What is this plugin's in the folder of `session`.
    pub(crate) fn session_folder(&self, session: &SessionId) -> PathBuf {
        let folder = self.home.join(SESSIONS_DIR).join(session.as_str());
        folder.join(PLUGIN_STATE_DIR).join(crate::ID)
    }

    pub(crate) fn has_session(&self, session: &SessionId) -> bool {
        self.home.join(SESSIONS_DIR).join(session.as_str()).is_dir()
    }

    /// Make that folder, unless the session is gone, which this then says.
    pub(crate) fn make_session_folder(&self, session: &SessionId) -> io::Result<bool> {
        let mut folder = self.home.join(SESSIONS_DIR).join(session.as_str());
        // Folder by folder, so that this never brings back one that was just deleted.
        for name in [PLUGIN_STATE_DIR, crate::ID] {
            folder.push(name);
            match files::private_dir_in(&folder) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                made => made?,
            }
        }
        Ok(true)
    }

    fn passes_file(&self, session: &SessionId) -> PathBuf {
        self.session_folder(session).join(PASSES_FILE)
    }

    /// What is known of `session`. An error is no reason to read it once more, which costs.
    pub(crate) fn about(&self, session: &SessionId) -> io::Result<About> {
        Ok(files::read(&self.passes_file(session))?.unwrap_or_default())
    }

    /// Replace what is kept of `session`. Nothing is kept of one that is gone.
    pub(crate) fn keep(&self, session: &SessionId, about: &mut About) -> io::Result<()> {
        let old = about.passes.len().saturating_sub(PASSES);
        about.passes.drain(..old);
        match self.make_session_folder(session)? {
            true => files::write(&self.passes_file(session), about),
            false => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
