//! What a nested `servo run` takes from the session whose command started it.
//!
//! It asks over the dispatcher socket, with the token of that command, so what it
//! gets is what holds for the caller at that moment, answers included.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::{
    Error, PermissionKind, PermissionMode, PermissionPattern, PermissionVerdict, Response, Result,
    VERSION,
};

use super::policy::Policy;
use crate::review::InheritedReview;

/// The request a nested run sends in place of an invocation.
pub(crate) const METHOD_INHERIT: &str = "permissions.inherit";

/// The session answers from memory, so one that has not by now is not going to.
const PATIENCE: Duration = Duration::from_secs(5);

/// Whether a file entry is read against a checkout.
pub(crate) fn is_relative(pattern: &str) -> bool {
    !pattern.starts_with(['/', '~'])
}

/// The relative `pattern`, as an entry about `checkout` alone.
pub(crate) fn anchored(checkout: &Path, pattern: &str) -> String {
    format!("{}/{pattern}", checkout.display())
}

/// One entry in force in the calling session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct InheritedEntry {
    pub(crate) pattern: PermissionPattern,
    pub(crate) verdict: PermissionVerdict,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<String>,
    /// A project's file holds it, so it can only tighten.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) from_project: bool,
}

impl InheritedEntry {
    /// Every entry of `policy`.
    pub(super) fn of(policy: &Policy) -> Vec<Self> {
        let commands = policy.commands.iter().map(|rule| Self {
            pattern: PermissionPattern::command(rule.glob.as_str()),
            verdict: rule.verdict,
            source: rule.source.clone(),
            from_project: rule.from_project,
        });
        // An `allow` about a file takes back only a refusal to write to a disk, and one of a
        // project's is refused when the config is read.
        let files = policy.files.iter().map(|file| Self {
            pattern: PermissionPattern::file(file.rule.pattern.as_str(), file.rule.access),
            verdict: file.rule.verdict,
            source: file.source.clone(),
            from_project: false,
        });
        commands.chain(files).collect()
    }
}

/// What decides the calling session's commands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inherited {
    pub(crate) mode: PermissionMode,
    pub(crate) entries: Vec<InheritedEntry>,
    pub(crate) answers: Vec<PermissionPattern>,
    pub(crate) read_only_commands: bool,
    /// Whether the calling session has no write access to its project.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) read_only: bool,
    /// The checkout its relative file entries are read against.
    pub(crate) checkout: PathBuf,
    /// Who reviews its commands in `auto`, and what the reviews go by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) review: Option<InheritedReview>,
}

impl Inherited {
    /// Ask the session listening on `socket`, as the holder of `token`.
    pub fn from_session(socket: &Path, token: &str) -> Result<Self> {
        let failed = |problem: String| {
            Error::Other(format!(
                "the session that started this run did not say what it may do: {problem}"
            ))
        };
        let io = |error: std::io::Error| failed(error.to_string());
        let mut stream = UnixStream::connect(socket).map_err(io)?;
        stream.set_read_timeout(Some(PATIENCE)).map_err(io)?;
        stream.set_write_timeout(Some(PATIENCE)).map_err(io)?;
        let request = serde_json::json!({
            "jsonrpc": VERSION,
            "id": 1,
            "method": METHOD_INHERIT,
            "params": {"token": token},
        });
        stream
            .write_all(format!("{request}\n").as_bytes())
            .map_err(io)?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).map_err(io)?;
        let response: Response<Self> = serde_json::from_str(&line)
            .map_err(|error| failed(format!("its answer could not be read: {error}")))?;
        match (response.result, response.error) {
            (Some(inherited), _) => Ok(inherited),
            (None, Some(error)) => Err(failed(error.message)),
            (None, None) => Err(failed("its answer was empty".to_owned())),
        }
    }

    /// The same, for a run that works in `checkout`. The calling session's
    /// relative file entries are about that checkout, and still guard the one they
    /// were written for when it is another.
    pub(crate) fn read_from(mut self, checkout: &Path) -> Self {
        if checkout == self.checkout {
            return self;
        }
        let anchored: Vec<InheritedEntry> = self
            .entries
            .iter()
            .filter(|entry| {
                entry.pattern.kind == PermissionKind::File
                    && entry.verdict != PermissionVerdict::Allow
                    && is_relative(&entry.pattern.pattern)
            })
            .cloned()
            .map(|mut entry| {
                entry.pattern.pattern = anchored(&self.checkout, &entry.pattern.pattern);
                entry
            })
            .collect();
        self.entries.extend(anchored);
        self
    }

    /// The mode the calling session is in.
    #[must_use]
    pub fn mode(&self) -> PermissionMode {
        self.mode
    }

    /// Whether the calling session has no write access to its project, which the run
    /// then has none to either.
    #[must_use]
    pub fn read_only(&self) -> bool {
        self.read_only
    }
}
