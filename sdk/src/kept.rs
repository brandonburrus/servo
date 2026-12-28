//! What sessions used that are gone: one line for each in [`KEPT_FILE`] under the servo
//! home, with counts and nothing that was said. The host writes them as it deletes, and
//! a report reads them beside the logs. The contract is `spec/tech/usage-records.md`.

use std::collections::HashMap;
use std::io::{self, BufRead as _, BufReader};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::{KEPT_FILE, USAGE_DIR};
use crate::protocol::{CacheTtl, SessionId, Usage, open_regular};

/// The version of a line this build writes, and the only one it reads.
pub const KEPT_VERSION: u32 = 1;

/// What a request of [`KeptUsage`] was for when it is one of `servo provider test --probe`.
pub const PROBE_PURPOSE: &str = "probe";

/// What one session used, kept when it was deleted, or what was used outside of any.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct KeptUsage {
    pub v: u32,
    /// Absent for what no session used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// The UTC day it was written down, `YYYY-MM-DD`.
    pub deleted: String,
    /// Where the session worked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The main checkout of the repository that `folder` is in or was in, when that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    pub requests: Vec<KeptRequest>,
}

/// One request, or one try of a request that was cut off.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct KeptRequest {
    /// The UTC day it was sent, `YYYY-MM-DD`.
    pub day: String,
    /// Which turn of the session sent it, counted from 1. Absent beside the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    /// Which request of the session it is, counted from 1. Its tries that were cut off have
    /// the same number. Absent beside the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u64>,
    pub provider: String,
    pub model: String,
    /// What it was for, beside the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// Absent when nothing came back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_ttl: Option<CacheTtl>,
    /// Whether it was cut off, so that `usage` is an estimate.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub estimated: bool,
}

impl KeptUsage {
    /// What `requests` used, written down on `day`.
    #[must_use]
    pub fn new(day: impl Into<String>, requests: Vec<KeptRequest>) -> Self {
        Self {
            v: KEPT_VERSION,
            session: None,
            deleted: day.into(),
            folder: None,
            root: None,
            requests,
        }
    }

    with_fields!(
        with_session => session: Option<SessionId>,
        with_folder => folder: Option<String>,
        with_root => root: Option<String>,
    );
}

impl KeptRequest {
    /// One request that was sent on `day`.
    #[must_use]
    pub fn new(
        day: impl Into<String>,
        provider: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            day: day.into(),
            provider: provider.into(),
            model: model.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_turn => turn: Option<u64>,
        with_round => round: Option<u64>,
        with_purpose => purpose: Option<String>,
        with_usage => usage: Option<Usage>,
        with_cache_ttl => cache_ttl: Option<CacheTtl>,
        with_estimated => estimated: bool,
    );
}

/// What is kept, in the order it was written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Kept {
    /// One for each session at most.
    pub usage: Vec<KeptUsage>,
    /// The lines, counted from 1, that this build cannot read.
    pub unread: Vec<usize>,
}

/// Where what is kept of deleted sessions is, under the servo home `home`.
#[must_use]
pub fn path(home: &Path) -> PathBuf {
    home.join(USAGE_DIR).join(KEPT_FILE)
}

/// What is kept under the servo home `home`. Of two lines for one session the last counts,
/// since a deletion that was cut short is done again.
///
/// # Errors
///
/// The file cannot be read, or is not a regular file. That there is none is no error.
pub fn read(home: &Path) -> io::Result<Kept> {
    #[derive(Deserialize)]
    struct Version {
        v: u32,
    }
    let file = match open_regular(&path(home)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Kept::default()),
        Err(error) => return Err(error),
    };
    let mut reader = BufReader::new(file);
    let mut kept = Kept::default();
    let mut places: HashMap<SessionId, usize> = HashMap::new();
    let mut line = Vec::new();
    for number in 1.. {
        line.clear();
        // What follows the last newline was never finished.
        if reader.read_until(b'\n', &mut line)? == 0 || !line.ends_with(b"\n") {
            break;
        }
        let ours = serde_json::from_slice::<Version>(&line).is_ok_and(|it| it.v == KEPT_VERSION);
        let usage = ours.then(|| serde_json::from_slice::<KeptUsage>(&line).ok());
        let Some(usage) = usage.flatten() else {
            kept.unread.push(number);
            continue;
        };
        let place = usage.session.clone().map(|session| {
            let next = kept.usage.len();
            *places.entry(session).or_insert(next)
        });
        match place.and_then(|place| kept.usage.get_mut(place)) {
            Some(before) => *before = usage,
            None => kept.usage.push(usage),
        }
    }
    Ok(kept)
}

#[cfg(test)]
mod tests;
