//! What a plugin may read of the sessions a project had.
//!
//! A plugin that learns from sessions, such as reflection, gets the short form here and not
//! the log: what commands, servers, and pages returned is left out, because it is most of the
//! text and somebody else's words. A plugin that reads it says so with
//! [`reads_sessions`](crate::Manifest::reads_sessions). The contract is
//! `spec/tech/reflection.md`.

use std::ops::Range;

use async_trait::async_trait;

use crate::protocol::Result;
use crate::protocol::{ModelRef, SessionId};

/// The sessions of the project that a session is in. See
/// [`SessionOps::past_sessions`](crate::SessionOps::past_sessions).
#[async_trait]
pub trait PastSessions: Send + Sync {
    /// The sessions that the owner started in this project, newest activity first. Those of
    /// agents and automations, and the ones that are not saved, are not among them.
    async fn list(&self) -> Result<Vec<PastSession>>;

    /// What `id`, one of [`list`](Self::list), holds, with secrets taken out as in an export.
    /// One that runs is read up to its last recorded event.
    async fn read(&self, id: &SessionId) -> Result<PastText>;
}

/// One session of a project.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PastSession {
    pub id: SessionId,
    pub title: Option<String>,
    /// When it began, in RFC 3339.
    pub started_at: Option<String>,
    /// When something last happened in it, in RFC 3339.
    pub updated_at: String,
    /// The model it was last on, whose provider has seen what is in it.
    pub model: Option<ModelRef>,
    /// Whether it is the session that asks.
    pub is_this: bool,
    /// Whether a process has it open.
    pub is_open: bool,
    /// What a plugin opened it for ([`NewSession::purpose`](crate::NewSession)).
    pub purpose: Option<String>,
}

impl PastSession {
    #[must_use]
    pub fn new(id: SessionId, title: Option<String>, updated_at: impl Into<String>) -> Self {
        Self {
            id,
            title,
            started_at: None,
            updated_at: updated_at.into(),
            model: None,
            is_this: false,
            is_open: false,
            purpose: None,
        }
    }

    with_fields!(
        with_started_at => started_at: Option<String>,
        with_model => model: Option<ModelRef>,
        with_is_this => is_this: bool,
        with_is_open => is_open: bool,
        with_purpose => purpose: Option<String>,
    );
}

/// What was said and done in a session, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PastText {
    pub parts: Vec<PastPart>,
    /// The number of the last event it was made of.
    pub until: u64,
}

impl PastText {
    #[must_use]
    pub fn new(parts: Vec<PastPart>, until: u64) -> Self {
        Self { parts, until }
    }
}

/// One thing in a session, with the number of its event in the log.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PastPart {
    pub seq: u64,
    pub what: PastWhat,
}

impl PastPart {
    #[must_use]
    pub fn new(seq: u64, what: PastWhat) -> Self {
        Self { seq, what }
    }
}

/// What a [`PastPart`] is.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PastWhat {
    /// A message of the owner's, without the files and skills that it named.
    Owner(PastWords),
    /// What the model replied, without what it thought.
    Model(String),
    /// A command that ran.
    Command(PastCommand),
    /// An agent that the model started, or gave more to do.
    Agent(PastTask),
    /// A permission question that the owner said no to: the line, and why if they said.
    Refused {
        line: String,
        reason: Option<PastWords>,
    },
    /// An `/undo`, with the names of the files that it put back.
    Undone { files: Vec<String> },
}

/// Text that the owner sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PastWords {
    pub text: String,
    /// Which bytes of `text` came from their keyboard or from Servo's own voice input. The
    /// rest may be somebody else's: see [`Input::keyed`](crate::Input::keyed).
    pub keyed: Vec<Range<usize>>,
}

impl PastWords {
    #[must_use]
    pub fn new(text: impl Into<String>, keyed: Vec<Range<usize>>) -> Self {
        Self {
            text: text.into(),
            keyed,
        }
    }
}

/// A command that ran.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PastCommand {
    /// The line without its comments and what it gave on standard input.
    pub line: String,
    /// Whether it succeeded. `None` when it was cut off, or went on as a background job.
    pub passed: Option<bool>,
    /// Whether the owner ran it and not the model.
    pub by_owner: bool,
    /// What an `mcp-` command was given on standard input, where its arguments can stand. Of
    /// other commands it is left out.
    pub given: Option<String>,
}

impl PastCommand {
    #[must_use]
    pub fn new(line: impl Into<String>, passed: Option<bool>) -> Self {
        Self {
            line: line.into(),
            passed,
            by_owner: false,
            given: None,
        }
    }

    with_fields!(
        with_by_owner => by_owner: bool,
        with_given => given: Option<String>,
    );
}

/// What an agent was told. That is the model's text and not the owner's.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PastTask {
    pub task: String,
    /// The agent definition that it was started from.
    pub definition: Option<String>,
    /// Whether it could only read.
    pub read_only: bool,
    /// How many requests to a model its session took in all.
    pub requests: u64,
}

impl PastTask {
    #[must_use]
    pub fn new(task: impl Into<String>) -> Self {
        Self {
            task: task.into(),
            definition: None,
            read_only: false,
            requests: 0,
        }
    }

    with_fields!(
        with_definition => definition: Option<String>,
        with_read_only => read_only: bool,
        with_requests => requests: u64,
    );
}
