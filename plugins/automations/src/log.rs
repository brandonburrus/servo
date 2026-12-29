//! The log of each automation: what started a run, how that ended, and what it cost.

use std::fs;
use std::io::{self, Write as _};
use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use servo_agent_sdk::{RunItem, SessionId};

use crate::state::{StateError, Store};

/// How many lines a log keeps.
const KEPT: usize = 1_000;

/// One line: a run that ended, or one that did not start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Line {
    /// When it began, or was passed over.
    pub(crate) at: Timestamp,
    pub(crate) by: By,
    /// What it was for, when a check found something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) item: Option<RunItem>,
    pub(crate) outcome: Outcome,
    /// Why, when there is something to say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ended: Option<Timestamp>,
    /// The first line of what the run answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) answer: Option<String>,
    #[serde(default)]
    pub(crate) cost_micros: u64,
    #[serde(default)]
    pub(crate) tokens: u64,
    /// What failed on GitHub that it is about, in a few words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) what: Option<String>,
    /// Which try it was to have the checks of a branch pass, from the second on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) nth: Option<u32>,
    /// Why it went to the session that it did, when there is something to say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) note: Option<String>,
}

/// What a run is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum By {
    Time,
    /// Something that a check found.
    Check,
    /// `servo automation run`, or the same in the terminal.
    Owner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Completed,
    Stopped,
    Failed,
    /// It did not start.
    Skipped,
    /// It did not start, because the runs before it did not help.
    GaveUp,
    /// What a check found was the work of an automation, or a model said that there is nothing
    /// to do about it.
    Ignored,
}

impl Outcome {
    /// The same in a sentence, for a run of which nothing else is known.
    pub(crate) fn said(self) -> &'static str {
        match self {
            Self::Completed => "It ended without an answer",
            Self::Stopped => "It was stopped",
            Self::Failed => "It failed",
            Self::Skipped | Self::GaveUp => "It did not start",
            Self::Ignored => "An automation did it",
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
            Self::Skipped | Self::GaveUp => "skipped",
            Self::Ignored => "ignored",
        }
    }
}

impl Line {
    /// A run that did not start, for the reason `why`.
    pub(crate) fn skipped(at: Timestamp, by: By, outcome: Outcome, why: impl Into<String>) -> Self {
        Self {
            at,
            by,
            item: None,
            outcome,
            why: Some(why.into()),
            session: None,
            ended: None,
            answer: None,
            cost_micros: 0,
            tokens: 0,
            what: None,
            nth: None,
            note: None,
        }
    }

    /// What there is to say of how it went, or why it did not start.
    pub(crate) fn how(&self) -> Option<String> {
        let how = self.why.as_ref().or(self.answer.as_ref())?;
        Some(match &self.note {
            Some(note) => format!("{how} ({note})"),
            None => how.clone(),
        })
    }

    /// The same after what it is about, and which try it was.
    pub(crate) fn said(&self) -> Option<String> {
        let how = self.how();
        let Some(what) = &self.what else {
            return how;
        };
        let what = match self.nth {
            Some(nth) => format!("{what}, try {nth}"),
            None => what.clone(),
        };
        Some(match how {
            Some(how) => format!("{what}: {how}"),
            None => what,
        })
    }

    /// The same with what it was for. The log needs no more than how to find that again.
    pub(crate) fn about(self, item: Option<&RunItem>) -> Self {
        let item = item.cloned().map(|mut item| {
            item.text = None;
            item
        });
        Self { item, ..self }
    }
}

impl Store {
    pub(crate) fn log_file(&self, name: &str) -> PathBuf {
        self.dir().join("log").join(format!("{name}.jsonl"))
    }

    /// Add `line` to the log of `name`.
    pub(crate) fn log(&self, name: &str, line: &Line) -> Result<(), StateError> {
        let path = self.log_file(name);
        let mut lines = self.read_log(name)?;
        let mut text = serde_json::to_string(line).unwrap_or_default();
        text.push('\n');
        // Rewritten only now and then, because most lines can be added at the end.
        if lines.len() >= KEPT + KEPT / 10 {
            lines.drain(..=lines.len() - KEPT);
            let kept = lines
                .iter()
                .filter_map(|line| serde_json::to_string(line).ok())
                .map(|line| line + "\n")
                .collect::<String>();
            return self.write(&path, (kept + &text).as_bytes());
        }
        let failed = |error| StateError::Io(path.clone(), error);
        let dir = self.dir().join("log");
        fs::create_dir_all(&dir).map_err(failed)?;
        let mut file = fs::OpenOptions::new();
        file.append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            file.mode(0o600);
        }
        file.open(&path)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(failed)
    }

    /// The last lines of the log of `name`, oldest first. One that cannot be read is left out:
    /// a crash can have cut it off.
    pub(crate) fn read_log(&self, name: &str) -> Result<Vec<Line>, StateError> {
        let path = self.log_file(name);
        match fs::read_to_string(&path) {
            Ok(text) => Ok(text
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(StateError::Io(path, error)),
        }
    }
}

#[cfg(test)]
mod tests;
