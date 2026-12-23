//! Holding every part of a line against a policy.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_sdk::{
    Command, PermissionCause, PermissionItem, PermissionMode, PermissionVerdict,
};

use super::line::{LineCommand, Reading, read};
use super::policy::{Allowed, Policy};

/// Where a line runs, and what of it Servo can look up.
#[derive(Clone, Default)]
pub(crate) struct Surroundings {
    /// The directory the line starts in.
    pub(crate) dir: PathBuf,
    /// The root of the checkout that holds it.
    pub(crate) checkout: PathBuf,
    pub(crate) home: Option<PathBuf>,
    /// Every other folder the line's commands can write under.
    pub(crate) writable: Vec<PathBuf>,
    /// The `PATH` its commands are found on.
    pub(crate) path: Option<OsString>,
    /// Whether a sandbox confines the line.
    pub(crate) confined: bool,
    /// The commands this session hosts, by name.
    pub(crate) hosted: Arc<BTreeMap<String, Arc<dyn Command>>>,
}

impl fmt::Debug for Surroundings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Surroundings")
            .field("dir", &self.dir)
            .field("checkout", &self.checkout)
            .field("writable", &self.writable)
            .field("confined", &self.confined)
            .field("hosted", &self.hosted.keys())
            .finish_non_exhaustive()
    }
}

/// A command this session hosts, that only its own word can settle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unsettled {
    /// The item in [`Examined::items`] to drop when the command turns out to
    /// touch only the session.
    pub(crate) item: usize,
    pub(crate) name: String,
    pub(crate) argv: Vec<String>,
}

/// What came of examining a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Examined {
    /// The commands and files that are not simply allowed, each with the verdict
    /// `ask` or `deny`. A line with none runs.
    pub(crate) items: Vec<PermissionItem>,
    /// Why the line could not be read, when it has to be asked about for it.
    pub(crate) unreadable: Option<String>,
    /// Items to settle by asking the command, before anyone else is.
    pub(crate) unsettled: Vec<Unsettled>,
    /// Every command on the line, for a Servo command that is checked again when
    /// it is invoked.
    pub(crate) commands: Vec<Vec<Option<String>>>,
    /// The line runs `git` as a read-only command, which holds only with the
    /// settings that keep it from running a program the model can change.
    pub(crate) hardened_git: bool,
}

impl Examined {
    /// A line nothing stands against.
    pub(crate) fn clear() -> Self {
        Self {
            items: Vec::new(),
            unreadable: None,
            unsettled: Vec::new(),
            commands: Vec::new(),
            hardened_git: false,
        }
    }

    /// The strictest thing said about any part of the line.
    pub(crate) fn verdict(&self) -> PermissionVerdict {
        self.items
            .iter()
            .map(|item| item.verdict)
            .chain(self.unreadable.is_some().then_some(PermissionVerdict::Ask))
            .max()
            .unwrap_or(PermissionVerdict::Allow)
    }
}

/// Decide `line`. It may block for as long as reading the line does, so a caller
/// on a runtime runs it on a blocking thread.
pub(crate) fn examine(line: &str, policy: &Policy, around: &Surroundings) -> Examined {
    let commands = match read(line) {
        Reading::Read(commands) => commands,
        Reading::Unreadable(why) => {
            let asked = policy.mode == PermissionMode::Manual || policy.guards();
            return Examined {
                unreadable: asked.then_some(why),
                ..Examined::clear()
            };
        }
    };
    decide(&commands, policy, around)
}

/// Decide a Servo command as it was invoked, where every word is known.
pub(crate) fn examine_command(argv: &[String], policy: &Policy, around: &Surroundings) -> Examined {
    let command = LineCommand {
        words: argv.iter().cloned().map(Some).collect(),
        span: None,
    };
    decide(&[command], policy, around)
}

fn decide(commands: &[LineCommand], policy: &Policy, _around: &Surroundings) -> Examined {
    let mut examined = Examined::clear();
    for command in commands {
        examined.commands.push(command.words.clone());
        let Some((verdict, cause)) = against(command, policy) else {
            continue;
        };
        let mut item = PermissionItem::command(command.words.clone(), verdict, cause);
        if let Some((start, end)) = command.span {
            item = item.at(start, end);
        }
        if let Some(Some(name)) = command.words.first() {
            item = item.suggesting(name.clone());
        }
        examined.items.push(item);
    }
    examined
}

/// What stands against one command, by the first row of the table that applies.
fn against(command: &LineCommand, policy: &Policy) -> Option<(PermissionVerdict, PermissionCause)> {
    let entry = |verdict| {
        policy
            .commands
            .iter()
            .find(|rule| rule.verdict == verdict && rule.glob.touches(&command.words))
            .map(|rule| {
                (
                    verdict,
                    PermissionCause::entry(rule.glob.as_str(), rule.source.clone()),
                )
            })
    };
    if let Some(denied) = entry(PermissionVerdict::Deny) {
        return Some(denied);
    }
    if policy
        .answers
        .iter()
        .any(|answer| matches!(answer, Allowed::Command(glob) if glob.covers(&command.words)))
    {
        return None;
    }
    if let Some(asked) = entry(PermissionVerdict::Ask) {
        return Some(asked);
    }
    let allowed = policy
        .commands
        .iter()
        .any(|rule| rule.verdict == PermissionVerdict::Allow && rule.glob.covers(&command.words));
    (!allowed && policy.mode == PermissionMode::Manual).then(|| {
        (
            PermissionVerdict::Ask,
            PermissionCause::mode(policy.mode, None),
        )
    })
}
