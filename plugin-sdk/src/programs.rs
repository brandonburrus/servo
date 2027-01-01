//! Agents that are another program: the owner's own Claude Code or Codex, which works on a
//! task with its own loop, tools and settings.
//!
//! The host starts the program and passes lines between it and a [`ProgramDriver`], which
//! knows its protocol and does no input or output itself.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Warning;
use crate::protocol::AgentProgram;

/// Where the owner lets a program work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProgramPlace {
    /// In a worktree of its own, each time.
    Worktree,
    /// In the folder of the session.
    Folder,
}

/// A program that the host found, and whether the owner lets it work in the project.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FoundProgram {
    pub name: AgentProgram,
    /// The first one on `PATH`, when there is one.
    pub path: Option<PathBuf>,
    /// The owner's answer for the project, when they gave one.
    pub allowed: Option<ProgramPlace>,
}

impl FoundProgram {
    #[must_use]
    pub fn new(name: AgentProgram, path: Option<PathBuf>, allowed: Option<ProgramPlace>) -> Self {
        Self {
            name,
            path,
            allowed,
        }
    }
}

/// What the host found of each program, as an extension of
/// [`HostContext`](crate::HostContext).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FoundPrograms(pub Vec<FoundProgram>);

impl FoundPrograms {
    #[must_use]
    pub fn new(found: Vec<FoundProgram>) -> Self {
        Self(found)
    }

    /// What was found of `name`.
    #[must_use]
    pub fn get(&self, name: AgentProgram) -> Option<&FoundProgram> {
        self.0.iter().find(|found| found.name == name)
    }
}

/// Something a program asks its owner.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProgramQuestion {
    /// What the driver calls it, for its answer.
    pub id: String,
    pub wants: ProgramWants,
    /// Why, in the program's own words.
    pub reason: Option<String>,
}

impl ProgramQuestion {
    #[must_use]
    pub fn new(id: impl Into<String>, wants: ProgramWants, reason: Option<String>) -> Self {
        Self {
            id: id.into(),
            wants,
            reason,
        }
    }
}

/// What a program wants to do.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProgramWants {
    /// Run a command line.
    Run(String),
    /// Write to files.
    Edit(Vec<String>),
    /// Something else: the name of a tool of its own, and what it gives that.
    Use { tool: String, input: String },
}

/// What a line of the program came to.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProgramNews {
    /// The conversation it works in.
    Session(String),
    /// A message.
    Said(String),
    /// It began something, which `what` spells and `about` puts in a few words.
    Began {
        id: String,
        what: String,
        about: String,
    },
    /// What it began is over.
    Ended {
        id: String,
        output: String,
        failed: bool,
    },
    Asks(ProgramQuestion),
    /// It no longer waits for the answer to a question.
    Withdrew(String),
    /// Tokens it used since the last such news.
    Used {
        input: u64,
        output: u64,
    },
    /// It has answered everything it was told.
    Done(Option<String>),
    /// Its plan has nothing left for now, in its own words, and when it has something again,
    /// in seconds since 1970.
    Limited {
        why: String,
        until: Option<u64>,
    },
    /// It cannot go on, in its own words.
    Failed(String),
}

/// What to write, and what came of a line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProgramStep {
    /// Lines for its input.
    pub input: Vec<String>,
    /// Lines for whoever is at its [side](ProgramLaunch::side).
    pub side: Vec<String>,
    pub news: Vec<ProgramNews>,
}

impl ProgramStep {
    #[must_use]
    pub fn with_input(mut self, line: impl Into<String>) -> Self {
        self.input.push(line.into());
        self
    }

    #[must_use]
    pub fn with_side(mut self, line: impl Into<String>) -> Self {
        self.side.push(line.into());
        self
    }

    #[must_use]
    pub fn with_news(mut self, news: ProgramNews) -> Self {
        self.news.push(news);
        self
    }
}

/// The protocol of one running program.
pub trait ProgramDriver: Send {
    /// It runs. What it is told can come before it has said anything.
    fn begin(&mut self) -> ProgramStep {
        ProgramStep::default()
    }

    /// Give it a task, or a message while it works.
    fn tell(&mut self, text: &str) -> ProgramStep;

    /// It wrote `line` to its output.
    fn read(&mut self, line: &str) -> ProgramStep;

    /// `line` came from its side.
    fn read_side(&mut self, _line: &str) -> ProgramStep {
        ProgramStep::default()
    }

    /// The owner answered question `id`: a yes, or a no and why.
    fn answer(&mut self, id: &str, answer: Result<(), String>) -> ProgramStep;

    /// Have it stop what it is doing, when its protocol has a word for that.
    fn interrupt(&mut self) -> ProgramStep {
        ProgramStep::default()
    }
}

/// How to start a program.
#[non_exhaustive]
pub struct ProgramLaunch {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Its whole environment.
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    pub driver: Box<dyn ProgramDriver>,
    /// A socket that something the program starts connects to.
    pub side: Option<PathBuf>,
    /// What it is told before its first task.
    pub about: String,
    /// What it is told before the next message of a conversation that goes on.
    pub notes: Vec<String>,
    /// What the owner should know about the place that it works in.
    pub warnings: Vec<Warning>,
}

impl ProgramLaunch {
    #[must_use]
    pub fn new(
        program: impl Into<PathBuf>,
        cwd: impl Into<PathBuf>,
        driver: Box<dyn ProgramDriver>,
    ) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
            cwd: cwd.into(),
            driver,
            side: None,
            about: String::new(),
            notes: Vec::new(),
            warnings: Vec::new(),
        }
    }

    with_fields!(
        with_args => args: Vec<String>,
        with_env => env: Vec<(String, String)>,
        with_side => side: Option<PathBuf>,
        with_about => about: String,
        with_notes => notes: Vec<String>,
        with_warnings => warnings: Vec<Warning>,
    );
}

impl fmt::Debug for ProgramLaunch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgramLaunch")
            .field("program", &self.program)
            .field("cwd", &self.cwd)
            .finish_non_exhaustive()
    }
}
