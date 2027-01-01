//! `storage.json`: what was trimmed from a session, and what the person said of it.
//!
//! It is beside the log and not in it, because an event would make the session look
//! used, and not in `meta.json`, because that is rebuilt from the log.

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::path::Path;

use nix::fcntl::{Flock, FlockArg};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::STORAGE_FILE;

use crate::durable;
use crate::store::read_private;

/// What is known about one session's storage.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    /// Whether nothing is to be removed from the session by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) kept: bool,
    /// When the person archived it. It is out of sight while its log has nothing later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) archived: Option<String>,
    /// Whether the person pinned it, which only says where a list shows it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) pinned: bool,
    /// The branch of the pull request that it was started from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) from_branch: Option<String>,
    /// What was removed, by kind.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) trimmed: BTreeMap<String, Trimmed>,
    /// What another version of Servo wrote, which a rewrite must not lose.
    #[serde(flatten)]
    other: Map<String, Value>,
}

/// One kind that was removed from a session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Trimmed {
    /// When it last was.
    pub(crate) at: String,
    /// The highest number a removed file had.
    pub(crate) through: u64,
}

impl Record {
    /// The record of the session in `dir`, which is empty when it has none.
    pub(crate) fn read(dir: &Path) -> io::Result<Self> {
        match read_private(&dir.join(STORAGE_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::from),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    /// Only what was removed, which is as true of a copy.
    pub(crate) fn of_trims(self) -> Self {
        Self {
            trimmed: self.trimmed,
            ..Self::default()
        }
    }

    /// Change the record of the session in `dir`, and answer what it is then.
    ///
    /// The person can keep a session that is open, so the session's own lock does not
    /// say who may write here. The directory is locked for the change instead.
    pub(crate) fn update(dir: &Path, change: impl FnOnce(&mut Self)) -> io::Result<Self> {
        let _writing = Flock::lock(File::open(dir)?, FlockArg::LockExclusive)
            .map_err(|(_, error)| io::Error::from(error))?;
        let before = Self::read(dir)?;
        let mut record = before.clone();
        change(&mut record);
        if record != before {
            record.write(dir)?;
        }
        Ok(record)
    }

    /// Write the record into `dir`, which nobody else writes to.
    pub(crate) fn write(&self, dir: &Path) -> io::Result<()> {
        durable::atomic_write(&dir.join(STORAGE_FILE), &serde_json::to_vec(self)?)
    }

    /// Whether the file `number` of `kind` is gone because it was trimmed.
    pub(crate) fn covers(&self, kind: &str, number: u64) -> bool {
        self.trimmed
            .get(kind)
            .is_some_and(|trimmed| number <= trimmed.through)
    }
}
