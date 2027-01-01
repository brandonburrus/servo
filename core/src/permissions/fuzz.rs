//! What the fuzz crate and the benchmarks reach of the check.

use std::path::Path;

use servo_agent_plugin_sdk::{
    CommandGlob, EarlierCommand, FileRule, PathGlob, PermissionAccess, PermissionMode,
    PermissionVerdict, ReviewPlace, Said, Speaker,
};

use super::{Policy, Surroundings, examine};
use crate::RedactionBoundary;
use crate::config::{AutoConfig, CommandRule, GuardedFile};
use crate::review::seen::Seen;

/// A policy to decide lines with, none of which run.
#[derive(Debug)]
pub struct LineCheck {
    policy: Policy,
    around: Surroundings,
}

impl LineCheck {
    /// A policy that asks about each of these commands and files, and about
    /// everything else when `manual`. Lines start in `folder`.
    ///
    /// # Panics
    ///
    /// When a glob cannot be read.
    #[must_use]
    pub fn new(commands: &[String], files: &[String], manual: bool, folder: &Path) -> Self {
        let verdict = PermissionVerdict::Ask;
        let file = |glob: &String| {
            let glob = PathGlob::parse(glob).expect("a file glob");
            GuardedFile {
                rule: FileRule::new(glob, PermissionAccess::Write, verdict),
                source: None,
            }
        };
        let command = |glob: &String| CommandRule {
            glob: CommandGlob::parse(glob).expect("a command glob"),
            verdict,
            source: None,
            from_project: false,
        };
        Self {
            policy: Policy {
                mode: if manual {
                    PermissionMode::Manual
                } else {
                    PermissionMode::All
                },
                commands: commands.iter().map(command).collect(),
                files: files.iter().map(file).collect(),
                ..Policy::default()
            },
            around: Surroundings {
                dir: folder.to_path_buf(),
                checkout: folder.to_path_buf(),
                path: std::env::var_os("PATH"),
                ..Surroundings::default()
            },
        }
    }

    /// The same in the mode `auto`, in a sandbox.
    #[must_use]
    pub fn in_auto(mut self) -> Self {
        self.policy.mode = PermissionMode::Auto;
        self.around.confined = true;
        self
    }

    /// Whether `line` is a plain edit of the project's own files.
    #[must_use]
    pub fn edits(&self, line: &str) -> bool {
        examine(line, &self.policy, &self.around)
            .review
            .is_some_and(|review| review.edits.is_some())
    }

    /// Decide that `line` is reviewed and gather what its reviewer is shown, after
    /// `earlier` commands and a tenth as many messages. How much of them it is shown.
    ///
    /// # Panics
    ///
    /// When the line needs no review, or does not fit in one.
    #[must_use]
    pub fn gathers(&self, line: &str, earlier: usize) -> usize {
        let examined = examine(line, &self.policy, &self.around);
        let review = examined.review.expect("a line to review");
        let seen = Seen {
            line: review.line,
            parts: vec![line.to_owned()],
            facts: Vec::new(),
            place: ReviewPlace::default(),
            said: vec![Said::new(Speaker::Owner, line); earlier / 10],
            earlier: vec![EarlierCommand::new(line, true); earlier],
            refused: Vec::new(),
            scripts: Vec::new(),
        };
        let request = seen
            .request(
                &AutoConfig::default(),
                None,
                &RedactionBoundary::new(None, None),
            )
            .expect("it fits");
        request.said.len() + request.earlier.len()
    }

    /// Whether `line` would run without a question.
    #[must_use]
    pub fn runs(&self, line: &str) -> bool {
        examine(line, &self.policy, &self.around).verdict() == PermissionVerdict::Allow
    }

    /// Whether everything `line` runs can be said.
    #[must_use]
    pub fn reads(&self, line: &str) -> bool {
        examine(line, &self.policy, &self.around)
            .unreadable
            .is_none()
    }
}
