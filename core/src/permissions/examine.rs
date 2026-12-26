//! Holding every part of a line against a policy.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_sdk::{
    Command, CommandGlob, PermissionCause, PermissionItem, PermissionMode, PermissionModeSource,
    PermissionVerdict,
};

use super::builtins::BUILTINS;
use super::entries::{Entries, Name};
use super::files;
use super::git;
use super::line::{LineCommand, Reading};
use super::links::Links;
use super::policy::{Allowed, Policy};
use super::read_only::{Standing, standing};
use super::reader::{read_command, read_line};
use super::runs::program;
use super::suggest::suggested;
use super::tools::Tools;

/// Why `servo` is refused when what tells it who started it is gone. An entry
/// could not say so, since it sees only the command's words.
const SERVO_ENV: &str = "a rule of Servo's own: a line that runs `servo` leaves its `SERVO_` \
                         variables alone";

/// Where a line runs, and what of it Servo can look up.
#[derive(Clone, Default)]
pub(crate) struct Surroundings {
    /// The directory the line starts in.
    pub(crate) dir: PathBuf,
    /// The root of the checkout that holds it.
    pub(crate) checkout: PathBuf,
    /// The root of the checkout the session works in, which is another one when
    /// the line runs elsewhere.
    pub(crate) workspace: PathBuf,
    /// The root of the checkout the owner's own session works in, when that is
    /// known: an agent can be in a worktree of its own.
    pub(crate) owners: Option<PathBuf>,
    pub(crate) home: Option<PathBuf>,
    /// Every other folder the line's commands can write under.
    pub(crate) writable: Vec<PathBuf>,
    /// The `PATH` its commands are found on.
    pub(crate) path: Option<OsString>,
    /// Whether a sandbox confines the line.
    pub(crate) confined: bool,
    /// The commands this session hosts, by name.
    pub(crate) hosted: Arc<BTreeMap<String, Arc<dyn Command>>>,
    /// The named shell it runs in.
    pub(crate) shell: Option<InShell>,
}

/// What the earlier commands of a named shell mean for a line that runs in it.
#[derive(Clone, Debug)]
pub(crate) struct InShell {
    pub(crate) name: String,
    /// The variables they changed or removed.
    pub(crate) changed: Vec<String>,
    /// One of those could alter what a read-only command does.
    pub(crate) may_alter_commands: bool,
    /// What `~` is there. A rule's `~` stays the owner's home.
    pub(crate) home: Option<PathBuf>,
    /// The `PATH` a command finds outside the shell, when the shell has another.
    pub(crate) usual_path: Option<OsString>,
}

impl Surroundings {
    /// What `~` in the line is.
    pub(super) fn tilde(&self) -> Option<&Path> {
        match &self.shell {
            Some(shell) => shell.home.as_deref(),
            None => self.home.as_deref(),
        }
    }

    /// The checkouts a relative file entry holds in: the one the line runs in, the
    /// session's, and for an agent its owner's.
    pub(super) fn checkouts(&self) -> Vec<&Path> {
        let mut checkouts = vec![self.checkout.as_path()];
        for checkout in [Some(&self.workspace), self.owners.as_ref()]
            .into_iter()
            .flatten()
        {
            if checkout.is_absolute() && !checkouts.contains(&checkout.as_path()) {
                checkouts.push(checkout);
            }
        }
        checkouts
    }
}

impl fmt::Debug for Surroundings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Surroundings")
            .field("dir", &self.dir)
            .field("checkout", &self.checkout)
            .field("writable", &self.writable)
            .field("confined", &self.confined)
            .field("hosted", &self.hosted.keys())
            .field("shell", &self.shell)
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
    /// Items for `git` that only reads, to drop as well when every one of
    /// `unsettled` turns out to touch only the session.
    pub(crate) git_reads: Vec<usize>,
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
            git_reads: Vec::new(),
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
    decide(&read_line(line, around), policy, around)
}

/// Decide a Servo command as it was invoked, where every word is known.
pub(crate) fn examine_command(argv: &[String], policy: &Policy, around: &Surroundings) -> Examined {
    decide(&read_command(argv, around), policy, around)
}

fn decide(reading: &Reading, policy: &Policy, around: &Surroundings) -> Examined {
    let links = Links::default();
    let check = Check {
        policy,
        around,
        entries: Entries::new(policy),
        tools: Tools::new(around, &links),
        reading,
    };
    let asked = policy.mode == PermissionMode::Manual || policy.guards();
    let unreadable = reading
        .unreadable
        .clone()
        .or_else(|| check.shadowed().then(|| SHADOWED.to_owned()));
    let mut examined = Examined {
        unreadable: unreadable.filter(|_| asked),
        ..Examined::clear()
    };
    let reads = check.reads_only();
    let mut asked = HashSet::new();
    for command in &reading.commands {
        check.command(command, &reads, &mut asked, &mut examined);
    }
    examined
        .items
        .extend(files::check(reading, policy, around, &links));
    if policy.mode == PermissionMode::Manual {
        let cause = mode_cause(policy);
        files::bare(reading, policy, around, &links, &cause, &mut examined.items);
    }
    examined
}

/// The mode as what asks.
fn mode_cause(policy: &Policy) -> PermissionCause {
    let source = match &policy.mode_source {
        PermissionModeSource::Config(file) => Some(file.clone()),
        _ => None,
    };
    PermissionCause::mode(policy.mode, source)
}

const SHADOWED: &str = "it gives a command it uses another meaning";

/// What the built-in list says about each command of a line.
#[derive(Default)]
struct Reads {
    standings: Vec<Standing>,
    git: GitReads,
}

/// Whether `git` counts, where the list has it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum GitReads {
    #[default]
    No,
    /// When the Servo commands beside it turn out to touch only the session.
    Depends,
    Yes,
}

/// Holds what was read from one line against the policy.
struct Check<'a> {
    policy: &'a Policy,
    around: &'a Surroundings,
    entries: Entries<'a>,
    tools: Tools<'a>,
    reading: &'a Reading,
}

impl Check<'_> {
    /// The commands on the built-in list, as they stand in this line. Empty when
    /// the list decides nothing.
    fn reads_only(&self) -> Reads {
        let mut reads = Reads::default();
        if self.policy.mode != PermissionMode::Manual
            || !self.policy.read_only_commands
            || self.reading.assigns
            || self
                .around
                .shell
                .as_ref()
                .is_some_and(|shell| shell.may_alter_commands)
        {
            return reads;
        }
        let standings: Vec<Standing> = self
            .reading
            .commands
            .iter()
            .map(|command| standing(command, &self.tools))
            .collect();
        // The settings that make git safe hold for the whole line, so nothing else
        // on it may be a command they could change.
        if self.around.confined
            && self.reading.unreadable.is_none()
            && standings.contains(&Standing::Git)
        {
            let beside = standings.iter().zip(&self.reading.commands);
            let mut git = GitReads::Yes;
            for (standing, command) in beside {
                let counts = match standing {
                    Standing::ReadOnly => true,
                    Standing::Git => self.trusts_git(command),
                    Standing::Ordinary => self.settled_servo_command(command),
                };
                if !counts {
                    git = GitReads::Depends;
                    if *standing == Standing::Git || !self.can_say(command) {
                        git = GitReads::No;
                        break;
                    }
                }
            }
            reads.git = git;
        }
        reads.standings = standings;
        reads
    }

    fn trusts_git(&self, command: &LineCommand) -> bool {
        git::folders(&command.words[1..], &command.places)
            .iter()
            .all(|folder| {
                folder
                    .as_ref()
                    .is_some_and(|folder| git::trusts(folder, self.around, &self.tools))
            })
    }

    /// Whether a command is one of Servo's that an entry or an answer lets run.
    fn settled_servo_command(&self, command: &LineCommand) -> bool {
        self.around.hosted.contains_key(command.name())
            && self.against(command, &command.argv()).is_none()
    }

    /// Whether a command is one of Servo's that nothing stands against but the
    /// mode, so that its own word settles it.
    fn can_say(&self, command: &LineCommand) -> bool {
        let words = command.argv();
        command.quiet
            && self.around.hosted.contains_key(command.name())
            && words.iter().all(Option::is_some)
            && matches!(
                self.against(command, &words),
                Some((_, PermissionCause::Mode { .. }))
            )
    }

    /// Whether the line gives a function the name of a command it then uses. What
    /// is said about the command would not be about what runs.
    fn shadowed(&self) -> bool {
        self.reading.functions.iter().any(|name| {
            self.reading
                .commands
                .iter()
                .any(|command| command.name() == name)
                && (BUILTINS.contains(&name.as_str())
                    || self.around.hosted.contains_key(name)
                    || self.tools.on_path(name).is_some())
        })
    }

    /// Add what stands against one command. `asked` are the ones already added,
    /// since the same command twice is one question.
    fn command(
        &self,
        command: &LineCommand,
        reads: &Reads,
        asked: &mut HashSet<(PermissionVerdict, Vec<Option<String>>)>,
        examined: &mut Examined,
    ) {
        let words = command.argv();
        let stands = self.against(command, &words);
        let at = examined.commands.len();
        examined.commands.push(words.clone());
        let Some((verdict, cause)) = stands else {
            return;
        };
        let mut git_reads = false;
        if matches!(cause, PermissionCause::Mode { .. }) {
            match reads.standings.get(at) {
                Some(Standing::ReadOnly) => return,
                Some(Standing::Git) if reads.git == GitReads::Yes => {
                    examined.hardened_git = true;
                    return;
                }
                Some(Standing::Git) => git_reads = reads.git == GitReads::Depends,
                _ => {}
            }
        }
        if !asked.insert((verdict, words.clone())) {
            return;
        }
        if git_reads {
            examined.git_reads.push(examined.items.len());
        }
        let mut item = PermissionItem::command(words, verdict, cause);
        if let Some((start, end)) = command.span() {
            item = item.at(start, end);
        }
        if verdict == PermissionVerdict::Ask {
            item.suggested = self.suggested(command, &item.words);
        }
        if let Some(argv) = self.speaks_for_itself(command, &item) {
            examined.unsettled.push(Unsettled {
                item: examined.items.len(),
                name: command.name().to_owned(),
                argv,
            });
        }
        examined.items.push(item);
    }

    /// What stands against one command, by the first row of the table that
    /// applies.
    fn against(
        &self,
        command: &LineCommand,
        words: &[Option<String>],
    ) -> Option<(PermissionVerdict, PermissionCause)> {
        let policy = self.policy;
        if command.servo_env && program(command.name()) == "servo" && policy.in_use() {
            return Some((PermissionVerdict::Deny, PermissionCause::guard(SERVO_ENV)));
        }
        let name = Name::of(command.name());
        let entry = |verdict| {
            self.entries
                .about(&name, verdict)
                .find(|rule| rule.glob.touches(words))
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
        if policy.answers.iter().any(
            |answer| matches!(answer, Allowed::Command(glob) if self.covers(glob, command, words)),
        ) {
            return None;
        }
        if let Some(asked) = entry(PermissionVerdict::Ask) {
            return Some(asked);
        }
        let allowed = self
            .entries
            .about(&name, PermissionVerdict::Allow)
            .any(|rule| self.covers(&rule.glob, command, words));
        (!allowed && policy.mode == PermissionMode::Manual)
            .then(|| (PermissionVerdict::Ask, mode_cause(policy)))
    }

    /// Whether a glob allows a command. One that names `cargo` does not allow
    /// `./x/cargo`, which could be anything.
    fn covers(&self, glob: &CommandGlob, command: &LineCommand, words: &[Option<String>]) -> bool {
        let names_path = glob
            .as_str()
            .split(' ')
            .next()
            .is_some_and(|name| name.contains('/'));
        glob.covers(words)
            && (names_path
                || !command.name().contains('/')
                || self.tools.is_itself(command.name(), &command.places))
    }

    fn suggested(&self, command: &LineCommand, words: &[Option<String>]) -> Option<String> {
        let written = command.name();
        // The short name covers the real file, and only that.
        let name = match written.rsplit_once('/') {
            Some((_, last)) if self.tools.is_itself(written, &command.places) => last,
            _ => written,
        };
        suggested(name, words)
    }

    /// The arguments of a Servo command that only the mode asks about, when they
    /// are all known. It can then say itself whether it does anything, and it cannot
    /// speak for a file its output goes to.
    fn speaks_for_itself(
        &self,
        command: &LineCommand,
        item: &PermissionItem,
    ) -> Option<Vec<String>> {
        let undecided = matches!(item.cause, PermissionCause::Mode { .. });
        (undecided && command.quiet && self.around.hosted.contains_key(command.name()))
            .then(|| item.words[1..].iter().cloned().collect())
            .flatten()
    }
}
