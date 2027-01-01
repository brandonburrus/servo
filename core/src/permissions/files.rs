//! Holding the paths a line writes out against the file rules.
//!
//! This is the half of a file rule that can ask before anything runs. The sandbox
//! has the other half, so a path that is known only when the line runs is left to
//! it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use servo_agent_plugin_sdk::{
    PathGlob, PathMatcher, PathPlaces, PermissionAccess, PermissionCause, PermissionItem,
    PermissionVerdict,
};

use super::disk::{Disk, Found};
use super::examine::Surroundings;
use super::git;
use super::inherit::is_relative;
use super::line::{LineCommand, Places, Reading, Span, Text, Word};
use super::links::{Links, plain};
use super::options::{is_long, mentions};
use super::policy::{Allowed, Policy};
use super::runs::program;
use super::walk::moved;

/// How many files of one word are asked about one by one.
const MOST_ITEMS: usize = 20;

const READ: PermissionAccess = PermissionAccess::Read;
const WRITE: PermissionAccess = PermissionAccess::Write;

/// Ask about, or refuse, the files a line names.
pub(super) fn check(
    reading: &Reading,
    policy: &Policy,
    around: &Surroundings,
    links: &Links,
) -> Vec<PermissionItem> {
    if policy.files.is_empty() {
        return Vec::new();
    }
    let mut files = Files {
        policy,
        around,
        rules: Rules::read(policy, around, links),
        disk: Disk::new(),
        links,
        items: Vec::new(),
    };
    for command in &reading.commands {
        if program(command.name()) == "mkdir" {
            for word in operands(&command.words[1..], "mZ").0 {
                for folder in moved(&command.places, word.known()).into_iter().flatten() {
                    files.disk.will_have(plain(&folder));
                }
            }
        }
    }
    for command in &reading.commands {
        files.command(command);
    }
    for redirect in &reading.redirects {
        files.word(&redirect.target, &redirect.places, redirect.access, false);
    }
    files.items
}

/// Whether an entry of the owner's allows writing to `device` by naming it. Only theirs
/// can allow anything, and one such as `**` was not written about a disk.
pub(super) fn allows_device(policy: &Policy, around: &Surroundings, device: Option<&str>) -> bool {
    let Some(device) = device else {
        return false;
    };
    let places = PathPlaces::new(&around.checkout, around.home.as_deref(), &around.writable);
    policy.files.iter().any(|file| {
        let rule = &file.rule;
        rule.verdict == PermissionVerdict::Allow
            && rule.access == WRITE
            && rule.pattern.as_str().starts_with("/dev/")
            && rule
                .pattern
                .resolve(&places)
                .is_ok_and(|matcher| matcher.is_match(Path::new(device)))
    })
}

/// Ask about the files a line opens with no command, as `> file` does. There is
/// no command to ask about, and in `manual` nothing changes a file unasked. A file
/// that a rule or an answer is about is settled by that.
pub(super) fn bare(
    reading: &Reading,
    policy: &Policy,
    around: &Surroundings,
    links: &Links,
    cause: &PermissionCause,
    items: &mut Vec<PermissionItem>,
) {
    let opened = reading.redirects.iter().filter(|redirect| redirect.bare);
    for redirect in opened {
        let access = redirect.access;
        let rules = Rules::read(policy, around, links);
        let allowed: Vec<PathMatcher> = policy
            .files
            .iter()
            .filter(|file| file.rule.verdict == PermissionVerdict::Allow)
            .filter(|file| file.rule.access == access)
            .filter_map(|file| file.rule.pattern.resolve(&places(around)).ok())
            .collect();
        let settled = |path: &Path| {
            rules.answered(path, access) || allowed.iter().any(|matcher| matcher.is_match(path))
        };
        let mut paths: Vec<(String, bool)> = Vec::new();
        for place in &redirect.places {
            let named = match (redirect.target.known(), place) {
                (Some(text), Some(place)) => place.join(text),
                (Some(text), None) => PathBuf::from(text),
                (None, _) => {
                    paths.push((format!("{}...", redirect.target.lead()), false));
                    continue;
                }
            };
            // Links are followed before `..` is taken out, as the kernel does it.
            let path = plain(&named);
            if !settled(&path) || !settled(&links.follow(&named)) {
                let text = path.display().to_string();
                let itself = path.is_absolute() && names_itself(&path, &text, around);
                paths.push((text, itself));
            }
        }
        for (text, itself) in paths {
            let known = |item: &PermissionItem| {
                item.path.as_deref() == Some(&text) && item.access == Some(access)
            };
            if items.iter().any(known) {
                continue;
            }
            let ask = PermissionVerdict::Ask;
            let mut item = PermissionItem::file(text.clone(), access, ask, cause.clone());
            if let Some((start, end)) = redirect.target.at {
                item = item.at(start, end);
            }
            if itself {
                item = item.suggesting(text);
            }
            items.push(item);
        }
    }
}

struct Files<'a> {
    policy: &'a Policy,
    around: &'a Surroundings,
    rules: Arc<Rules>,
    disk: Disk,
    links: &'a Links,
    items: Vec<PermissionItem>,
}

/// One thing found about a path.
#[derive(Clone, Copy)]
struct Finding {
    verdict: PermissionVerdict,
    /// Which of the policy's files says so.
    rule: usize,
}

impl Files<'_> {
    fn command(&mut self, command: &LineCommand) {
        // A program is a file that is read too, when it is named as one.
        if command.name().contains('/') {
            self.word(&command.words[0], &command.places, READ, false);
        }
        for word in &command.words[1..] {
            let parts = inside(word);
            // `--file=x` is itself a file only when there is one of that name.
            let exists = |text: &str| {
                command
                    .places
                    .iter()
                    .flatten()
                    .any(|place| place.join(text).symlink_metadata().is_ok())
            };
            if parts.is_empty() || word.known().is_some_and(exists) {
                self.word(word, &command.places, READ, false);
            }
            for part in parts {
                self.word(&part, &command.places, READ, false);
            }
        }
        for target in written(command, &self.disk) {
            if target.unread {
                for folder in moved(&target.places, target.word.known()).iter().flatten() {
                    self.unread(folder, WRITE, target.word.at);
                }
                continue;
            }
            self.word(&target.word, &target.places, WRITE, target.deep);
        }
    }

    /// Ask about `folder`, of which only a part was looked at, when a rule could be about
    /// something in it.
    fn unread(&mut self, folder: &Path, access: PermissionAccess, at: Option<Span>) {
        let real = self.links.follow(folder);
        let reaches = |matcher: &PathMatcher| {
            let mut starts = matcher.starts().iter();
            starts.any(|start| start.starts_with(&real) || real.starts_with(start))
        };
        let rules = Arc::clone(&self.rules);
        let mut guards = rules.guards(self.policy, access);
        if let Some((rule, _)) = guards.find(|(_, matcher)| reaches(matcher)) {
            // Nobody knows that it is about one of them, so none is refused.
            let verdict = PermissionVerdict::Ask;
            self.item(&plain(folder), access, &Finding { verdict, rule }, at);
        }
    }

    /// Hold every path a word can be against the rules.
    fn word(&mut self, word: &Word, places: &Places, access: PermissionAccess, deep: bool) {
        if !self.rules.guard(self.policy, access) {
            return;
        }
        let mut found: Vec<(PathBuf, Finding)> = Vec::new();
        let mut unread = Vec::new();
        for place in places {
            let paths = match (&word.text, place) {
                (Text::Known(text), _) if text.is_empty() => continue,
                (Text::Known(text), Some(place)) => vec![place.join(text)],
                (Text::Known(text), None) if text.starts_with('/') => vec![PathBuf::from(text)],
                (Text::Pattern(pattern), place) if place.is_some() || pattern.starts_with('/') => {
                    let place = place.as_deref().unwrap_or(Path::new("/"));
                    let matches = self.disk.matches(pattern, place);
                    unread.extend(matches.unread);
                    matches.found
                }
                _ => continue,
            };
            for path in paths {
                if let Some(finding) = self.path(&path, access, deep) {
                    found.push((plain(&path), finding));
                }
            }
        }
        for folder in unread {
            self.unread(&folder, access, word.at);
        }
        if found.len() > MOST_ITEMS
            && let Some(folder) = shared_folder(&found)
            && let Some((_, strictest)) = found.iter().max_by_key(|(_, finding)| finding.verdict)
        {
            self.item(&folder, access, strictest, word.at);
            return;
        }
        for (path, finding) in &found {
            self.item(path, access, finding, word.at);
        }
    }

    /// What the rules say about one path, by the first row that applies.
    fn path(&mut self, path: &Path, access: PermissionAccess, deep: bool) -> Option<Finding> {
        let written = plain(path);
        let real = self.links.follow(path);
        let mut strictest: Option<Finding> = None;
        let mut take = |finding: Finding| {
            if strictest
                .as_ref()
                .is_none_or(|before| finding.verdict > before.verdict)
            {
                strictest = Some(finding);
            }
        };
        for (rule, matcher) in self.rules.guards(self.policy, access) {
            let verdict = self.policy.files[rule].rule.verdict;
            let stands = |path: &Path| {
                matcher.is_match(path)
                    && (verdict == PermissionVerdict::Deny || !self.rules.answered(path, access))
            };
            if stands(&written) || real != written && stands(&real) {
                take(Finding { verdict, rule });
            } else if deep {
                match self.held(&real, matcher, &stands) {
                    Found::Yes => take(Finding { verdict, rule }),
                    // Nobody knows that it holds one, so it is not refused.
                    Found::Unsure => take(Finding {
                        verdict: PermissionVerdict::Ask,
                        rule,
                    }),
                    Found::No => {}
                }
            }
        }
        strictest
    }

    /// Whether a folder holds a file that `stands` names, looking only where the
    /// rule can have one.
    fn held(&self, folder: &Path, matcher: &PathMatcher, stands: &dyn Fn(&Path) -> bool) -> Found {
        let mut unsure = false;
        for start in matcher.starts() {
            let root = if start.starts_with(folder) {
                start.as_path()
            } else if folder.starts_with(start) {
                folder
            } else {
                continue;
            };
            match self.disk.holds(root, stands) {
                Found::Yes => return Found::Yes,
                Found::Unsure => unsure = true,
                Found::No => {}
            }
        }
        if unsure { Found::Unsure } else { Found::No }
    }

    fn item(&mut self, path: &Path, access: PermissionAccess, finding: &Finding, at: Option<Span>) {
        let rule = &self.policy.files[finding.rule];
        let text = path.display().to_string();
        let cause = PermissionCause::entry(rule.rule.pattern.as_str(), rule.source.clone());
        let mut item = PermissionItem::file(text.clone(), access, finding.verdict, cause);
        if let Some((start, end)) = at {
            item = item.at(start, end);
        }
        if finding.verdict == PermissionVerdict::Ask && names_itself(path, &text, self.around) {
            item = item.suggesting(text);
        }
        let same =
            |other: &&mut PermissionItem| other.path == item.path && other.access == item.access;
        match self.items.iter_mut().find(same) {
            Some(before) if before.verdict >= item.verdict => {}
            Some(before) => *before = item,
            None => self.items.push(item),
        }
    }
}

/// Whether a path written as a glob names that path and no other.
fn names_itself(path: &Path, text: &str, around: &Surroundings) -> bool {
    !text.contains('*')
        && PathGlob::parse(text)
            .and_then(|glob| glob.resolve(&places(around)))
            .is_ok_and(|matcher| matcher.is_match(path))
}

fn places(around: &Surroundings) -> PathPlaces<'_> {
    PathPlaces::new(&around.checkout, around.home.as_deref(), &around.writable)
}

/// The rules and the answers about files, read against the disk.
struct Rules {
    key: RulesKey,
    /// Each rule that can ask or refuse, by its place in the policy.
    guards: Vec<(usize, PathMatcher)>,
    answers: Vec<(PermissionAccess, PathMatcher)>,
}

/// Everything [`Rules`] are read from, apart from where links lead.
#[derive(PartialEq, Eq)]
struct RulesKey {
    guards: Vec<(usize, String)>,
    answers: Vec<(String, PermissionAccess)>,
    checkout: PathBuf,
    workspace: PathBuf,
    owners: Option<PathBuf>,
    home: Option<PathBuf>,
    writable: Vec<PathBuf>,
}

/// The rules of the last few lines. Reading them takes longer than everything else
/// about a line, and they rarely change from one to the next.
static READ_RULES: Mutex<Vec<Arc<Rules>>> = Mutex::new(Vec::new());
const MOST_READ: usize = 4;

impl Rules {
    fn read(policy: &Policy, around: &Surroundings, links: &Links) -> Arc<Self> {
        let key = RulesKey {
            guards: policy
                .files
                .iter()
                .enumerate()
                .filter(|(_, file)| file.rule.verdict != PermissionVerdict::Allow)
                .map(|(index, file)| (index, file.rule.pattern.as_str().to_owned()))
                .collect(),
            answers: policy
                .answers
                .iter()
                .filter_map(|answer| match answer {
                    Allowed::File(glob, access) => Some((glob.as_str().to_owned(), *access)),
                    Allowed::Command(_) => None,
                })
                .collect(),
            checkout: around.checkout.clone(),
            workspace: around.workspace.clone(),
            owners: around.owners.clone(),
            home: around.home.clone(),
            writable: around.writable.clone(),
        };
        let mut read = READ_RULES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(rules) = read
            .iter()
            .find(|rules| rules.key == key && rules.still_hold(links))
        {
            return Arc::clone(rules);
        }
        let places = places(around);
        // A line run in another checkout still reaches these.
        let elsewhere: Vec<PathPlaces<'_>> = around.checkouts()[1..]
            .iter()
            .map(|checkout| PathPlaces::new(checkout, around.home.as_deref(), &around.writable))
            .collect();
        // A rule that cannot be read stopped the start, unless a folder has gone
        // odd since. The sandbox still has it then.
        let guards = policy
            .files
            .iter()
            .enumerate()
            .filter(|(_, file)| file.rule.verdict != PermissionVerdict::Allow)
            .flat_map(|(index, file)| {
                let pattern = &file.rule.pattern;
                let others: &[PathPlaces<'_>] = if is_relative(pattern.as_str()) {
                    &elsewhere
                } else {
                    &[]
                };
                std::iter::once(&places)
                    .chain(others)
                    .filter_map(move |places| Some((index, pattern.resolve(places).ok()?)))
            })
            .collect();
        let answers = policy
            .answers
            .iter()
            .filter_map(|answer| match answer {
                Allowed::File(glob, access) => Some((*access, glob.resolve(&places).ok()?)),
                Allowed::Command(_) => None,
            })
            .collect();
        let rules = Arc::new(Self {
            key,
            guards,
            answers,
        });
        read.retain(|other| other.key != rules.key);
        if read.len() >= MOST_READ {
            read.remove(0);
        }
        read.push(Arc::clone(&rules));
        rules
    }

    /// Whether every link the rules were read through still leads where it did.
    fn still_hold(&self, links: &Links) -> bool {
        self.guards
            .iter()
            .map(|(_, matcher)| matcher)
            .chain(self.answers.iter().map(|(_, matcher)| matcher))
            .all(|matcher| {
                let starts = matcher.starts();
                starts
                    .iter()
                    .all(|start| starts.contains(&links.follow(start)))
            })
    }

    /// Whether a rule is about this kind of access at all.
    fn guard(&self, policy: &Policy, access: PermissionAccess) -> bool {
        self.guards(policy, access).next().is_some()
    }

    fn guards<'b>(
        &'b self,
        policy: &'b Policy,
        access: PermissionAccess,
    ) -> impl Iterator<Item = (usize, &'b PathMatcher)> {
        self.guards
            .iter()
            .filter(move |(index, _)| policy.files[*index].rule.access == access)
            .map(|(index, matcher)| (*index, matcher))
    }

    /// Whether the owner allowed this for the session.
    fn answered(&self, path: &Path, access: PermissionAccess) -> bool {
        self.answers
            .iter()
            .any(|(allowed, matcher)| *allowed == access && matcher.is_match(path))
    }
}

/// The folder all of these are in.
fn shared_folder(found: &[(PathBuf, Finding)]) -> Option<PathBuf> {
    let (first, _) = found.first()?;
    first
        .ancestors()
        .skip(1)
        .find(|folder| found.iter().all(|(path, _)| path.starts_with(folder)))
        .map(Path::to_path_buf)
}

/// Paths a word can hold behind something else: `--file=x`, `-fx`, `if=x`, `@x`.
fn inside(word: &Word) -> Vec<Word> {
    let Some(text) = word.known() else {
        return Vec::new();
    };
    let mut parts = Vec::new();
    if text.starts_with('-')
        && !text.starts_with("--")
        && let Some(value) = text.char_indices().nth(2).map(|(at, _)| &text[at..])
    {
        parts.push(value);
    }
    if let Some((_, value)) = text.split_once('=') {
        parts.push(value);
    }
    if text.starts_with('@') {
        parts.push(text);
    }
    parts
        .into_iter()
        .map(|part| part.strip_prefix('@').unwrap_or(part))
        .map(|part| Word::new(Text::Known(part.to_owned()), word.at))
        .collect()
}

/// A path a command writes.
struct Target {
    word: Word,
    places: Places,
    /// What is under it goes too.
    deep: bool,
    /// It is a folder that gets more files than may be looked at.
    unread: bool,
}

/// What the commands known to write are given to write.
fn written(command: &LineCommand, disk: &Disk) -> Vec<Target> {
    let mut targets = written_as_read(command, disk);
    // `-S` takes a value in GNU's tools and none in those of macOS, where the next
    // word is a file.
    let suffix = |word: &Word| {
        word.known().is_some_and(|text| {
            text.starts_with('-') && !text.starts_with("--") && text.ends_with('S')
        })
    };
    if matches!(program(command.name()).as_str(), "cp" | "install")
        && command.words[1..].iter().any(suffix)
    {
        let mut without = command.clone();
        without.words.retain(|word| !suffix(word));
        targets.extend(written_as_read(&without, disk));
    }
    targets
}

/// How they take their words.
fn written_as_read(command: &LineCommand, disk: &Disk) -> Vec<Target> {
    let words = &command.words[1..];
    let each = |operands: Vec<Word>, deep: bool| -> Vec<Target> {
        operands
            .into_iter()
            .map(|word| Target {
                word,
                places: command.places.clone(),
                deep,
                unread: false,
            })
            .collect()
    };
    match program(command.name()).as_str() {
        "rm" => each(operands(words, "").0, true),
        "touch" => each(operands(words, "dtrA").0, false),
        "truncate" => each(operands(words, "sr").0, false),
        "mkdir" => each(operands(words, "mZ").0, false),
        "rmdir" | "tee" => each(operands(words, "").0, false),
        // The first word is the mode or the owner, which names no file.
        "chmod" | "chown" | "chgrp" => {
            each(operands(words, "").0, mentions(words, 'R', "--recursive"))
        }
        "shred" => each(operands(words, "ns").0, false),
        "dd" => {
            let outputs = words
                .iter()
                .filter_map(|word| {
                    let path = word.known()?.strip_prefix("of=")?;
                    Some(Word::new(Text::Known(path.to_owned()), word.at))
                })
                .collect();
            each(outputs, false)
        }
        "sed" => {
            let suffixes = in_place(words);
            if suffixes.is_empty() {
                return Vec::new();
            }
            let files = operands(words, "efl").0;
            // The first is the script, unless an option gives that.
            let scripted = mentions(words, 'e', "--expression") || mentions(words, 'f', "--file");
            let kept = files
                .iter()
                .skip(usize::from(!scripted))
                .flat_map(|file| {
                    suffixes
                        .iter()
                        .flat_map(|suffix| kept_by_sed(file, suffix, command, disk))
                })
                .collect();
            let mut targets = each(files, false);
            targets.extend(each(kept, false));
            targets
        }
        "mv" => {
            let (mut all, into) = operands(words, "tS");
            let to_last = into.is_none();
            let mut targets = put(command, &all, into, disk);
            if to_last {
                all.pop();
            }
            targets.extend(each(all, true));
            targets
        }
        "cp" => {
            let (all, into) = operands(words, "tS");
            put(command, &all, into, disk)
        }
        // A hard link is another name for what it links, so that is written too.
        "ln" => {
            let (mut all, into) = operands(words, "tS");
            let here = Word::new(Text::Known(".".to_owned()), None);
            let into = into.or_else(|| (all.len() == 1).then_some(here));
            let to_last = into.is_none();
            let mut targets = put(command, &all, into, disk);
            if to_last {
                all.pop();
            }
            targets.extend(each(all, false));
            targets
        }
        "install" => {
            let (all, into) = operands(words, "tSmogBfT");
            if mentions(words, 'd', "--directory") {
                each(all, false)
            } else {
                put(command, &all, into, disk)
            }
        }
        "rsync" => {
            let (mut all, _) = operands(words, "efTBM");
            // The other machine's files are its own.
            let remote = |word: &Word| {
                word.lead()
                    .split_once(':')
                    .is_some_and(|(host, _)| !host.contains('/'))
            };
            if all.last().is_some_and(remote) {
                return Vec::new();
            }
            for word in &mut all {
                if remote(word) {
                    let name = word.lead().rsplit([':', '/']).next().unwrap_or_default();
                    word.text = Text::Known(name.to_owned());
                }
            }
            let mut targets = put(command, &all, None, disk);
            // The value of a long option can come last, so the folder may be any
            // word after the first.
            if let [_, between @ .., _] = all.as_slice() {
                targets.extend(each(between.to_vec(), true));
            }
            let deletes = |word: &str| word.starts_with("--del");
            if words.iter().filter_map(Word::known).any(deletes) {
                targets.extend(each(
                    all.into_iter().next_back().into_iter().collect(),
                    true,
                ));
            }
            targets
        }
        "git" => git_writes(command),
        _ => Vec::new(),
    }
}

/// What `git` writes in the working tree.
fn git_writes(command: &LineCommand) -> Vec<Target> {
    let Some((subcommand, at)) = git::subcommand(&command.words[1..]) else {
        return Vec::new();
    };
    let deep = match subcommand {
        "add" => false,
        "rm" | "mv" | "restore" | "checkout" | "clean" => true,
        _ => return Vec::new(),
    };
    let places = git::folders(&command.words[1..], &command.places);
    let mut paths = operands(&command.words[1 + at + 1..], "bBes").0;
    if subcommand == "clean" && paths.is_empty() {
        paths.push(Word::new(Text::Known(".".to_owned()), command.words[0].at));
    }
    paths
        .into_iter()
        .filter_map(|mut word| {
            let mut places = places.clone();
            if let Text::Known(text) = &word.text {
                let (path, from_top) = pathspec(text)?;
                if from_top {
                    for place in places.iter_mut().flatten() {
                        let top = place.ancestors().find(|above| above.join(".git").exists());
                        if let Some(top) = top.map(Path::to_path_buf) {
                            *place = top;
                        }
                    }
                }
                // Git matches a pattern itself, when the shell was kept from it.
                word.text = if path.contains(['*', '?', '[']) {
                    Text::Pattern(path.to_owned())
                } else {
                    Text::Known(path.to_owned())
                };
            }
            Some(Target {
                word,
                places,
                deep,
                unread: false,
            })
        })
        .collect()
}

/// The path in one of git's own path patterns, and whether it starts at the top of
/// the repository. `None` when it only leaves something out.
fn pathspec(text: &str) -> Option<(&str, bool)> {
    let Some(rest) = text.strip_prefix(':') else {
        return Some((text, false));
    };
    let (path, from_top) = if let Some(rest) = rest.strip_prefix('(') {
        let (words, path) = rest.split_once(')')?;
        if words.split(',').any(|word| word == "exclude") {
            return None;
        }
        (path, words.split(',').any(|word| word == "top"))
    } else {
        let path = rest.trim_start_matches(['/', '!', '^']);
        let signs = &rest[..rest.len() - path.len()];
        if signs.contains(['!', '^']) {
            return None;
        }
        (path, signs.contains('/'))
    };
    Some((if path.is_empty() { "." } else { path }, from_top))
}

/// Where a command that puts files somewhere writes them: under its last word when
/// that is a folder, or else at it.
fn put(command: &LineCommand, all: &[Word], into: Option<Word>, disk: &Disk) -> Vec<Target> {
    let (to, from) = match &into {
        Some(into) => (into, all),
        None => match all.split_last() {
            Some((to, from)) if !from.is_empty() => (to, from),
            _ => return Vec::new(),
        },
    };
    let itself = Target {
        word: to.clone(),
        places: command.places.clone(),
        deep: false,
        unread: false,
    };
    let Some(folder) = to.known() else {
        return vec![itself];
    };
    let under = moved(&command.places, Some(folder));
    let is_folder = into.is_some()
        || from.len() > 1
        || folder.ends_with('/')
        || under
            .iter()
            .flatten()
            .any(|place| disk.is_folder(&plain(place)));
    if !is_folder {
        return vec![itself];
    }
    let mut targets = Vec::new();
    for word in from {
        let Some(names) = landing(word, &command.places, disk) else {
            targets.push(Target {
                word: to.clone(),
                places: command.places.clone(),
                deep: false,
                unread: true,
            });
            continue;
        };
        for name in names {
            targets.push(Target {
                word: Word::new(name, to.at),
                places: under.clone(),
                deep: true,
                unread: false,
            });
        }
    }
    targets
}

/// The names what `word` stands for gets in the folder it is put in. `None` when there are
/// more than may be looked at.
fn landing(word: &Word, places: &Places, disk: &Disk) -> Option<Vec<Text>> {
    let known = |name: &str| Text::Known(name.to_owned());
    Some(match &word.text {
        // `a/.` and `a/` are what the folder holds, to `cp` and to `rsync`.
        Text::Known(path) if path.ends_with('/') || path.ends_with("/.") || path == "." => {
            let mut names: Vec<Text> = places
                .iter()
                .flatten()
                .map(|place| disk.names(&place.join(path)))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .flatten()
                .map(Text::Known)
                .collect();
            // Whether `a/` is the folder or what it holds depends on which `cp`.
            if path.ends_with('/') {
                names.extend(
                    Path::new(path)
                        .file_name()
                        .and_then(|name| name.to_str().map(known)),
                );
            }
            names
        }
        Text::Known(path) => Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .map(known)
            .into_iter()
            .collect(),
        Text::Pattern(pattern) => places
            .iter()
            .flatten()
            .map(|place| {
                let matches = disk.matches(pattern, place);
                matches.unread.is_empty().then_some(matches.found)
            })
            .collect::<Option<Vec<_>>>()?
            .iter()
            .flatten()
            .filter_map(|path| path.file_name()?.to_str().map(known))
            .collect(),
        _ => Vec::new(),
    })
}

/// The words of a command that are not options, and the folder `-t` names. A
/// letter in `valued` takes the next word when nothing is attached to it.
fn operands(words: &[Word], valued: &str) -> (Vec<Word>, Option<Word>) {
    let mut operands = Vec::new();
    let mut into = None;
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let Some(option) = word
            .known()
            .filter(|text| text.starts_with('-') && text.len() > 1)
        else {
            operands.push(word.clone());
            continue;
        };
        if option == "--" {
            operands.extend(words.cloned());
            break;
        }
        if let Some(long) = option.strip_prefix("--") {
            if is_long(option, "--target-directory") {
                into = match long.split_once('=') {
                    Some((_, folder)) => Some(Word::new(Text::Known(folder.to_owned()), word.at)),
                    None => words.next().cloned(),
                };
            }
            continue;
        }
        let letters = &option[1..];
        let Some(at) = letters.find(|letter| valued.contains(letter)) else {
            continue;
        };
        let attached = &letters[at + 1..];
        let value = if attached.is_empty() {
            words.next().cloned()
        } else {
            Some(Word::new(Text::Known(attached.to_owned()), word.at))
        };
        if letters[at..].starts_with('t') && valued.contains("tS") {
            into = value;
        }
    }
    (operands, into)
}

/// What `sed` adds to the names of the files it writes back, for the copies it keeps. None
/// when it writes nothing back, and an empty one when it keeps no copy.
///
/// The `sed` of macOS takes the word after `-i` for it, and that of GNU, which can be there
/// too, does not.
fn in_place(words: &[Word]) -> Vec<String> {
    let mut suffixes = Vec::new();
    for (at, word) in words.iter().enumerate() {
        let Some(text) = word.known() else { continue };
        if text == "--" {
            break;
        }
        if text.starts_with("--") {
            if is_long(text, "--in-place") {
                let suffix = text.split_once('=').map_or("", |(_, suffix)| suffix);
                suffixes.push(suffix.to_owned());
            }
            continue;
        }
        let Some(letters) = text.strip_prefix('-') else {
            continue;
        };
        // After one of these comes a script, a file, or a length.
        let Some(found) = letters.find(['e', 'f', 'l', 'i', 'I']) else {
            continue;
        };
        if !letters[found..].starts_with(['i', 'I']) {
            continue;
        }
        let attached = &letters[found + 1..];
        suffixes.push(attached.to_owned());
        if attached.is_empty() && cfg!(target_os = "macos") {
            let next = words.get(at + 1).and_then(Word::known);
            let next = next.filter(|next| !next.contains('/'));
            suffixes.extend(next.map(str::to_owned));
        }
    }
    suffixes
}

/// The names of the copies that `sed` keeps of what `file` stands for.
fn kept_by_sed(file: &Word, suffix: &str, command: &LineCommand, disk: &Disk) -> Vec<Word> {
    if suffix.is_empty() {
        return Vec::new();
    }
    let files = match &file.text {
        Text::Known(name) => vec![PathBuf::from(name)],
        // One with too many files is asked about already.
        Text::Pattern(pattern) => command
            .places
            .iter()
            .flatten()
            .flat_map(|place| disk.matches(pattern, place).found)
            .collect(),
        _ => Vec::new(),
    };
    files
        .iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?;
            // In GNU's, a `*` stands for the name, and a `/` puts the copy elsewhere.
            let copy = if suffix.contains('*') {
                suffix.replace('*', name)
            } else {
                format!("{name}{suffix}")
            };
            let copy = if suffix.contains('*') && copy.contains('/') {
                PathBuf::from(copy)
            } else {
                path.with_file_name(copy)
            };
            Some(Word::new(Text::Known(copy.to_str()?.to_owned()), file.at))
        })
        .collect()
}
