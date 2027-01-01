//! Holding every part of a line against a policy.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use servo_agent_plugin_sdk::{
    Allowance, AllowedBy, Command, CommandGlob, PermissionAccess, PermissionCause, PermissionItem,
    PermissionMode, PermissionVerdict,
};

use super::builtins::BUILTINS;
use super::entries::{Entries, Name};
use super::files;
use super::git;
use super::harmful::{self, Harm, harm};
use super::line::{LineCommand, LineInput, Reading, Text, Word};
use super::links::Links;
use super::plain;
use super::policy::{Allowed, Policy};
use super::read_only::{Standing, standing};
use super::reader::{read_command, read_line};
use super::runs::program;
use super::scripts;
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
    /// Whether a program offered them to the model, which needs no yes to call one then.
    pub(crate) offered: bool,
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
    /// Whether what ran earlier in a named shell could make a command do something else
    /// than its name says.
    pub(super) fn commands_altered(&self) -> bool {
        let shell = self.shell.as_ref();
        shell.is_some_and(|shell| shell.may_alter_commands)
    }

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

/// One place on a line where a command only its own model line may use was named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelOnlyPlace {
    pub(crate) name: String,
    /// The words after the program name; `None` is a word known only when the line runs.
    pub(crate) argv: Vec<Option<String>>,
    /// Whether every word of `argv` is known.
    pub(crate) all_known: bool,
    /// What the line writes out for its standard input.
    pub(crate) input: LineInput,
    /// Whether an invocation already used this place.
    pub(crate) used: bool,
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
    /// Places a command only its own model line may use was named.
    pub(crate) model_only: Vec<ModelOnlyPlace>,
    /// The line runs `git` as a read-only command, which holds only with the
    /// settings that keep it from running a program the model can change.
    pub(crate) hardened_git: bool,
    /// What a review needs, for a line the mode `auto` decides something about.
    pub(crate) review: Option<ToReview>,
    /// What lets the commands run that `items` does not have.
    pub(crate) allowed: Option<Allowance>,
}

/// What is known about a line that a model may have to review.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ToReview {
    /// The line without its comments.
    pub(crate) line: String,
    /// The paths it names, when all it does is edit the project's own files.
    pub(crate) edits: Option<Vec<PathBuf>>,
    /// The files it runs as scripts.
    pub(crate) scripts: Vec<PathBuf>,
    /// The hosts its addresses name, each with a port when one is written.
    pub(crate) hosts: Vec<String>,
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
            model_only: Vec::new(),
            hardened_git: false,
            review: None,
            allowed: None,
        }
    }

    /// Take `allowance` as why a command of the line runs, unless there is one that says
    /// more.
    pub(crate) fn allow(&mut self, allowance: Allowance) {
        if self
            .allowed
            .as_ref()
            .is_none_or(|known| known.by < allowance.by)
        {
            self.allowed = Some(allowance);
        }
    }

    /// Whether only the mode `auto` stands against the line, so that a review
    /// settles it.
    pub(crate) fn needs_review(&self) -> bool {
        self.review.is_some()
            && self.verdict() == PermissionVerdict::Ask
            && self
                .items
                .iter()
                .all(|item| matches!(item.cause, PermissionCause::Mode { .. }))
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
    examine_and_read(line, policy, around).0
}

/// The same, with what was read.
pub(super) fn examine_and_read(
    line: &str,
    policy: &Policy,
    around: &Surroundings,
) -> (Examined, Reading) {
    let reading = read_line(line, around);
    let mut examined = decide(&reading, policy, around);
    if let Some(review) = &mut examined.review {
        review.line = reading.without_comments(line);
    }
    (examined, reading)
}

/// The entry or the answer that allows each command of `reading`, where one does.
pub(super) fn allowing(
    reading: &Reading,
    policy: &Policy,
    around: &Surroundings,
) -> Vec<Option<PermissionCause>> {
    let links = Links::default();
    let check = Check::new(reading, policy, around, &links);
    let commands = reading.commands.iter();
    commands
        .map(|command| {
            let (_, glob, source) = check.allowed_by(command, &command.argv())?;
            Some(PermissionCause::entry(glob.as_str(), source.cloned()))
        })
        .collect()
}

/// Decide a Servo command as it was invoked, where every word is known.
pub(crate) fn examine_command(argv: &[String], policy: &Policy, around: &Surroundings) -> Examined {
    decide(&read_command(argv, around), policy, around)
}

/// A line as reviews remember it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recalled {
    /// The line without its comments, which is what tells it from another.
    pub(crate) line: String,
    /// What would be suggested for each command on it.
    pub(crate) kinds: Vec<String>,
    /// Nobody can say where all of its comments are.
    is_unreadable: bool,
}

impl Recalled {
    /// The line as a reviewer may see it. Of one that could not be read, everything goes that
    /// could be a comment, because a comment can argue for a line.
    pub(crate) fn shown(&self) -> String {
        if !self.is_unreadable {
            return self.line.clone();
        }
        let before = |line: &str| {
            let mut last = ' ';
            let end = line.char_indices().find(|&(_, letter)| {
                let starts = letter == '#' && (last.is_whitespace() || ";&|()".contains(last));
                last = letter;
                starts
            });
            line[..end.map_or(line.len(), |(at, _)| at)]
                .trim_end()
                .to_owned()
        };
        let lines: Vec<String> = self.line.lines().map(before).collect();
        lines.join("\n").trim().to_owned()
    }
}

/// The lines that were read last. Most events about a line come right after it was looked at,
/// and are taken in while they are written, where nothing should wait for a reader.
static LAST_READ: Mutex<VecDeque<(String, Recalled)>> = Mutex::new(VecDeque::new());
const MOST_LAST_READ: usize = 64;

/// `line` as reviews are remembered by. It may block for as long as reading the line does.
pub(crate) fn remembered_as(line: &str) -> Recalled {
    let known = || LAST_READ.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, read)) = known().iter().find(|(read, _)| read == line) {
        return read.clone();
    }
    let reading = read_line(line, &Surroundings::default());
    let kinds = reading.commands.iter();
    let kinds = kinds.filter_map(|command| suggested(command.name(), &command.argv()));
    let read = Recalled {
        line: reading.without_comments(line),
        kinds: kinds.collect(),
        is_unreadable: reading.unreadable.is_some(),
    };
    let mut known = known();
    if known.len() == MOST_LAST_READ {
        known.pop_front();
    }
    known.push_back((line.to_owned(), read.clone()));
    read
}

fn decide(reading: &Reading, policy: &Policy, around: &Surroundings) -> Examined {
    let links = Links::default();
    let check = Check::new(reading, policy, around, &links);
    let asked = policy.mode != PermissionMode::All || policy.guards();
    let unreadable = reading
        .unreadable
        .clone()
        .or_else(|| check.shadowed().then(|| SHADOWED.to_owned()));
    let mut examined = Examined {
        unreadable: unreadable.filter(|_| asked),
        ..Examined::clear()
    };
    let reads = check.reads_only();
    let mut asked = HashMap::new();
    for command in &reading.commands {
        check.command(command, &reads, &mut asked, &mut examined);
    }
    if examined.unreadable.is_none() {
        for command in &reading.commands {
            let Some(hosted) = around.hosted.get(command.name()) else {
                continue;
            };
            let argv: Vec<Option<String>> = command.argv().into_iter().skip(1).collect();
            if hosted.model_only(&argv) {
                let all_known = argv.iter().all(Option::is_some);
                examined.model_only.push(ModelOnlyPlace {
                    name: command.name().to_owned(),
                    argv,
                    all_known,
                    input: command.input.clone(),
                    used: false,
                });
            }
        }
    }
    check.harmful_line(&mut examined);
    examined
        .items
        .extend(files::check(reading, policy, around, &links));
    if policy.mode != PermissionMode::All {
        let cause = mode_cause(policy);
        files::bare(reading, policy, around, &links, &cause, &mut examined.items);
    }
    if policy.mode == PermissionMode::Auto {
        examined.review = Some(ToReview {
            line: String::new(),
            edits: plain::edits(reading, around, &check.tools, &links),
            scripts: scripts::run_by(reading),
            hosts: scripts::hosts(reading),
        });
    }
    examined
}

/// The mode as what asks.
fn mode_cause(policy: &Policy) -> PermissionCause {
    PermissionCause::mode(policy.mode, policy.mode_file())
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

impl<'a> Check<'a> {
    fn new(
        reading: &'a Reading,
        policy: &'a Policy,
        around: &'a Surroundings,
        links: &'a Links,
    ) -> Self {
        Self {
            policy,
            around,
            entries: Entries::new(policy),
            tools: Tools::new(around, links),
            reading,
        }
    }

    /// The commands on the built-in list, as they stand in this line. Empty when
    /// the list decides nothing.
    fn reads_only(&self) -> Reads {
        let mut reads = Reads::default();
        if self.policy.mode == PermissionMode::All
            || !self.policy.read_only_commands
            || self.reading.assigns
            || self.around.commands_altered()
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

    /// Whether a command has the name of one of Servo's and is certain to be that one. On a
    /// line that sets `PATH` it could be any program. A named shell that did so earlier finds
    /// Servo's own first all the same.
    fn is_servos(&self, command: &LineCommand) -> bool {
        self.around.hosted.contains_key(command.name()) && !self.reading.assigns
    }

    /// Whether a command is one of Servo's that nothing stands against but the
    /// mode, so that its own word settles it.
    fn can_say(&self, command: &LineCommand) -> bool {
        let words = command.argv();
        command.quiet
            && !self.only_hands_on(command)
            && self.is_servos(command)
            && words.iter().all(Option::is_some)
            && matches!(
                self.against(command, &words),
                Some((_, PermissionCause::Mode { .. }))
            )
    }

    /// Whether a command hands work to an agent, or a question to another session, and does
    /// nothing else. In `auto` that needs no review, because each command the agent runs is
    /// checked, and what answers a question runs none.
    fn only_hands_on(&self, command: &LineCommand) -> bool {
        self.policy.mode == PermissionMode::Auto
            && !self.around.commands_altered()
            && !self.tools.on_changed_path()
            && self.is_servos(command)
            && command.quiet
            && (self.only_starts_agent(command) || self.only_asks_session(command))
    }

    fn only_asks_session(&self, command: &LineCommand) -> bool {
        command.name() == crate::others::COMMAND
            && command
                .words
                .get(1)
                .and_then(Word::known)
                .is_some_and(|verb| verb == "ask")
    }

    fn only_starts_agent(&self, command: &LineCommand) -> bool {
        command.name() == "agent"
            // Nothing checks what an agent that is another program runs.
            && self
                .around
                .hosted
                .get("agent")
                .is_some_and(|agent| !agent.model_only(&command.argv()[1..]))
            && command
                .words
                .get(1)
                .and_then(Word::known)
                .is_some_and(|verb| matches!(verb, "start" | "send"))
    }

    /// Whether a command is one that a program offered to the model, and does nothing else. A
    /// word that is known only once the line runs is held to the rules when it is invoked.
    fn is_offered(&self, command: &LineCommand, words: &[Option<String>]) -> bool {
        let named = |hosted: &Arc<dyn Command>| {
            let words = words[1..].iter().cloned().map(Option::unwrap_or_default);
            hosted.starts(&words.collect::<Vec<_>>()).is_none()
        };
        self.around.offered
            && command.quiet
            && self.is_servos(command)
            && !self.around.commands_altered()
            && !self.tools.on_changed_path()
            && !crate::plugins::is_shell_word(command.name())
            && self.around.hosted.get(command.name()).is_some_and(named)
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

    /// Add what stands against one command. `asked` are the ones already added, each with
    /// the place of its item, since the same command twice is one question.
    fn command(
        &self,
        command: &LineCommand,
        reads: &Reads,
        asked: &mut HashMap<(PermissionVerdict, Vec<Option<String>>), usize>,
        examined: &mut Examined,
    ) {
        let words = command.argv();
        let stands = self.against(command, &words);
        let at = examined.commands.len();
        examined.commands.push(words.clone());
        let Some((verdict, cause)) = stands else {
            examined.allow(self.allowance(command, &words));
            return;
        };
        let mut git_reads = false;
        if matches!(cause, PermissionCause::Mode { .. }) {
            if self.only_hands_on(command) || self.is_offered(command, &words) {
                examined.allow(self.policy.allowance(AllowedBy::Mode));
                return;
            }
            match reads.standings.get(at) {
                Some(Standing::ReadOnly) => {
                    examined.allow(self.policy.allowance(AllowedBy::ReadOnly));
                    return;
                }
                Some(Standing::Git) if reads.git == GitReads::Yes => {
                    examined.hardened_git = true;
                    examined.allow(self.policy.allowance(AllowedBy::ReadOnly));
                    return;
                }
                Some(Standing::Git) => git_reads = reads.git == GitReads::Depends,
                _ => {}
            }
        }
        let mut item = PermissionItem::command(words.clone(), verdict, cause);
        let speaks = self.speaks_for_itself(command, &item);
        if let Some(&same) = asked.get(&(verdict, words.clone())) {
            // An item goes only when every command it stands for would let it.
            if !git_reads {
                examined.git_reads.retain(|at| *at != same);
            }
            if speaks.is_none() {
                examined
                    .unsettled
                    .retain(|unsettled| unsettled.item != same);
            }
            return;
        }
        asked.insert((verdict, words), examined.items.len());
        if git_reads {
            examined.git_reads.push(examined.items.len());
        }
        if let Some((start, end)) = command.span() {
            item = item.at(start, end);
        }
        if verdict == PermissionVerdict::Ask {
            item.suggested = self.suggested(command, &item.words);
        }
        if let Some(argv) = speaks {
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
        let without_options = past_options(words);
        let entry = |verdict| {
            self.entries
                .about(&name, verdict)
                .find(|rule| {
                    let mut written =
                        std::iter::once(words).chain(without_options.iter().map(Vec::as_slice));
                    written.any(|words| rule.glob.touches(words))
                })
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
        if let Some(refused) = self.harmful(command, words) {
            return Some((
                PermissionVerdict::Deny,
                PermissionCause::guard(refused.reason()),
            ));
        }
        let allowed = self.allowed_by(command, words);
        if matches!(allowed, Some((AllowedBy::Session, ..))) {
            return None;
        }
        if let Some(asked) = entry(PermissionVerdict::Ask) {
            return Some(asked);
        }
        (allowed.is_none() && policy.mode != PermissionMode::All)
            .then(|| (PermissionVerdict::Ask, mode_cause(policy)))
    }

    /// The answer or the entry that allows a command, the answer first, and the file that
    /// the entry is in.
    fn allowed_by(
        &self,
        command: &LineCommand,
        words: &[Option<String>],
    ) -> Option<(AllowedBy, &'a CommandGlob, Option<&'a String>)> {
        let policy = self.policy;
        let answered = policy.answers.iter().find_map(|answer| match answer {
            Allowed::Command(glob) if self.covers(glob, command, words) => Some(glob),
            _ => None,
        });
        if let Some(glob) = answered {
            return Some((AllowedBy::Session, glob, None));
        }
        let name = Name::of(command.name());
        self.entries
            .about(&name, PermissionVerdict::Allow)
            .find(|rule| self.covers(&rule.glob, command, words))
            .map(|rule| (AllowedBy::Entry, &rule.glob, rule.source.as_ref()))
    }

    /// What Servo refuses a command for by itself. An entry of the owner's, or an answer,
    /// takes that back when its own words name the harm: `sudo` does for any `sudo`,
    /// and `rm` says nothing about `rm -rf /`.
    fn harmful(&self, command: &LineCommand, words: &[Option<String>]) -> Option<Harm> {
        let home = self.around.home.as_deref();
        let harmful = harm(command, home)?;
        let names_it = |glob: &CommandGlob| {
            let words = glob.as_str().split(' ');
            let written = LineCommand {
                words: words
                    .map(|word| Word::new(Text::Known(word.to_owned()), None))
                    .collect(),
                ..command.clone()
            };
            harm(&written, home) == Some(harmful)
        };
        let by_entry = self.policy.commands.iter().any(|rule| {
            !rule.from_project
                && match rule.verdict {
                    PermissionVerdict::Allow => self.covers(&rule.glob, command, words),
                    _ => rule.glob.touches(words),
                }
                && names_it(&rule.glob)
        });
        let by_answer = || {
            self.policy.answers.iter().any(|answer| {
                matches!(answer, Allowed::Command(glob)
                    if self.covers(glob, command, words) && names_it(glob))
            })
        };
        (!by_entry && !by_answer()).then_some(harmful)
    }

    /// Refuse what is harmful about the line itself and not about a command on it.
    fn harmful_line(&self, examined: &mut Examined) {
        if let Some(function) = &self.reading.copies_itself {
            examined.items.push(PermissionItem::command(
                vec![Some(function.clone())],
                PermissionVerdict::Deny,
                PermissionCause::guard(Harm::Copies.reason()),
            ));
        }
        for redirect in &self.reading.redirects {
            if redirect.access == PermissionAccess::Write
                && harmful::overwrites(redirect)
                && !files::allows_device(self.policy, self.around, redirect.target.known())
            {
                let mut item = PermissionItem::file(
                    redirect.target.lead(),
                    redirect.access,
                    PermissionVerdict::Deny,
                    PermissionCause::guard(Harm::Disk.reason()),
                );
                if let Some((start, end)) = redirect.target.at {
                    item = item.at(start, end);
                }
                examined.items.push(item);
            }
        }
    }

    /// What lets a command run that nothing stands against.
    fn allowance(&self, command: &LineCommand, words: &[Option<String>]) -> Allowance {
        let policy = self.policy;
        if policy.mode == PermissionMode::All {
            return policy.allowance(AllowedBy::Mode);
        }
        match self.allowed_by(command, words) {
            Some((by, glob, source)) => policy
                .allowance(by)
                .with_entry(glob.as_str())
                .with_source(source.cloned()),
            None => policy.allowance(AllowedBy::Entry),
        }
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
        (undecided && command.quiet && self.is_servos(command))
            .then(|| item.words[1..].iter().cloned().collect())
            .flatten()
    }
}

/// The command without the options that stand right after its name, for an entry that asks
/// about a subcommand or refuses it: `git push` is in `git -C x push` too. Which option takes
/// the next word as its value is not known here, so there is one reading for each way that it
/// can be. Reading too much asks or refuses once too often, so it is never used to allow.
fn past_options(words: &[Option<String>]) -> Vec<Vec<Option<String>>> {
    let is_option = |at: usize| match words.get(at) {
        Some(Some(word)) => word.starts_with(['-', '+']),
        _ => false,
    };
    let mut readings = Vec::new();
    let mut at = 1;
    while is_option(at) {
        at += 1;
        // A word after an option is its value, or already the subcommand.
        if !is_option(at) && at < words.len() {
            let rest = |from: usize| words[..1].iter().chain(&words[from..]).cloned().collect();
            readings.push(rest(at));
            if at + 1 < words.len() {
                readings.push(rest(at + 1));
            }
            at += 1;
        }
    }
    readings
}
