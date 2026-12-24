//! What the fuzz crate and the benchmarks reach of the check.

use std::path::Path;

use servo_agent_sdk::{
    CommandGlob, FileRule, PathGlob, PermissionAccess, PermissionMode, PermissionVerdict,
};

use super::{Policy, Surroundings, examine};
use crate::config::{CommandRule, GuardedFile};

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
