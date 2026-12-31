//! Letting `git` read without a question, when nothing it reads with is a program
//! the model can change.
//!
//! Git runs programs its configuration names. Some of those are turned off for the
//! run, with [`hardened_git_env`]. The rest are looked for in the configuration
//! itself, because turning off a filter would show differences that are not there.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use servo_agent_sdk::resolve_links;

use super::examine::Surroundings;
use super::line::{Places, Word};
use super::options::{Given, Grammar, all, leading};
use super::tools::Tools;

/// How long git has to say what its configuration is.
const LIMIT: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 2 });

/// Settings that keep git from running what the project holds: a program that
/// watches files, a hook, the configuration of a repository planted in it, and
/// whatever one repository inside another is configured with.
const SETTINGS: [(&str, &str); 4] = [
    ("core.fsmonitor", "false"),
    ("core.hooksPath", "/dev/null"),
    ("safe.bareRepository", "explicit"),
    ("diff.ignoreSubmodules", "dirty"),
];

/// Options in front of the subcommand.
const GLOBAL: Grammar = Grammar {
    flags: "P",
    valued: "C",
    long: "literal-pathspecs no-optional-locks no-pager",
    ..Grammar::NONE
};

/// `concat!` takes only literals, so what `diff` shares with `log` is one too.
macro_rules! diff_options {
    () => {
        "abbrev? binary cc check color? color-moved? color-words? compact-summary \
         diff-algorithm= diff-filter= dirstat? dst-prefix= exit-code find-copies? \
         find-copies-harder find-renames? full-index function-context histogram \
         ignore-all-space ignore-blank-lines ignore-cr-at-eol ignore-space-at-eol \
         ignore-space-change indent-heuristic inter-hunk-context= merge-base minimal name-only \
         name-status no-abbrev no-color no-color-moved no-ext-diff no-indent-heuristic no-patch \
         no-prefix no-relative no-renames no-textconv numstat patch patch-with-raw \
         patch-with-stat patience pickaxe-all pickaxe-regex quiet raw relative? shortstat \
         src-prefix= stat? summary text unified? word-diff? word-diff-regex= \
         ws-error-highlight="
    };
}

const LOG: Grammar = Grammar {
    flags: "EFPRWabcgimpstuwz",
    valued: "GLSln",
    attached: "BCMU",
    long: concat!(
        diff_options!(),
        " abbrev-commit after= all all-match ancestry-path? author= author-date-order \
         basic-regexp before= boundary branches? cherry cherry-mark cherry-pick children \
         clear-decorations committer= date= date-order decorate? decorate-refs= \
         decorate-refs-exclude= dense do-walk encoding? exclude= extended-regexp first-parent \
         fixed-strings follow format? full-diff full-history glob= graph grep= grep-reflog= \
         invert-grep left-only left-right log-size max-count= max-parents? merges min-parents? \
         no-abbrev-commit no-decorate no-graph no-mailmap no-max-parents no-merges \
         no-min-parents no-notes no-walk? not notes? oneline parents perl-regexp pretty? \
         regexp-ignore-case relative-date remotes? reverse right-only show-linear-break? \
         show-pulls simplify-by-decoration simplify-merges since= skip= source sparse tags? \
         topo-order until= use-mailmap walk-reflogs"
    ),
    digits: true,
};

/// The subcommands that only read, with the options each accepts. An option whose value
/// git takes only when it is attached ends in `?`, one that must have a value included:
/// the next word is read as an option of its own.
const COMMANDS: [(&str, Grammar); 7] = [
    (
        "status",
        Grammar {
            flags: "bsz",
            attached: "u",
            long: "ahead-behind branch column? find-renames? ignored? long no-ahead-behind \
                   no-branch no-column no-renames null porcelain? renames short show-stash \
                   untracked-files?",
            ..Grammar::NONE
        },
    ),
    (
        "diff",
        Grammar {
            flags: "RWabpsuwz",
            valued: "GSl",
            attached: "BCMU",
            long: concat!(diff_options!(), " cached staged"),
            ..Grammar::NONE
        },
    ),
    ("log", LOG),
    ("show", LOG),
    (
        "blame",
        Grammar {
            flags: "bcefklnpstw",
            valued: "L",
            attached: "CM",
            long: "abbrev? color-by-age color-lines date= encoding? first-parent ignore-rev= \
                   incremental line-porcelain minimal no-progress porcelain progress reverse \
                   root score-debug show-email show-name show-number show-stats since= until=",
            ..Grammar::NONE
        },
    ),
    (
        "rev-parse",
        Grammar {
            flags: "q",
            long: "abbrev-ref? absolute-git-dir all branches? default= exclude? flags \
                   git-common-dir git-dir git-path= glob? is-bare-repository is-inside-git-dir \
                   is-inside-work-tree is-shallow-repository no-flags no-revs not path-format? \
                   prefix= quiet remotes? revs-only short? show-cdup show-object-format? \
                   show-prefix show-ref-format show-toplevel since? symbolic \
                   symbolic-full-name tags? until? verify",
            ..Grammar::NONE
        },
    ),
    (
        "ls-files",
        Grammar {
            flags: "cdfikmorstuvz",
            valued: "x",
            long: "abbrev? cached deduplicate deleted directory eol error-unmatch exclude= \
                   exclude-per-directory= exclude-standard format= full-name ignored killed \
                   modified no-empty-directory others resolve-undo sparse stage unmerged \
                   with-tree=",
            ..Grammar::NONE
        },
    ),
];

/// Whether the words after `git` only read, whatever the configuration is.
pub(super) fn only_reads(arguments: &[Word]) -> bool {
    let Some((_, at)) = leading(arguments, &GLOBAL) else {
        return false;
    };
    let Some((command, rest)) = arguments[at..].split_first() else {
        return false;
    };
    COMMANDS
        .iter()
        .find(|(name, _)| command.known() == Some(name))
        .and_then(|(_, grammar)| all(rest, grammar))
        .is_some_and(|read| {
            let mut options = read.options.iter();
            !options.any(|given| given.value_reads_as_option() || checks_signatures(given))
        })
}

/// Whether an option has git show who signed a commit, which runs a program.
fn checks_signatures(given: &Given) -> bool {
    matches!(given.name.as_str(), "format" | "pretty")
        && given
            .value
            .as_ref()
            .is_some_and(|format| format.known().is_none_or(names_signature))
}

/// Whether a commit format has a `%G` placeholder, which may have a sign in it.
fn names_signature(format: &str) -> bool {
    format
        .split('%')
        .skip(1)
        .any(|rest| rest.trim_start_matches(['+', '-', ' ']).starts_with('G'))
}

/// Everything `git` takes in front of a subcommand, for one that is only looked
/// through for its paths.
const ANY: Grammar = Grammar {
    flags: "Pp",
    valued: "Cc",
    long: "bare exec-path? git-dir= literal-pathspecs namespace= no-optional-locks \
           no-pager no-replace-objects paginate work-tree=",
    ..Grammar::NONE
};

/// The subcommand, and where it is in the words after `git`.
pub(super) fn subcommand(arguments: &[Word]) -> Option<(&str, usize)> {
    let (_, at) = leading(arguments, &ANY)?;
    Some((arguments.get(at)?.known()?, at))
}

/// Where git runs, after its own `-C`.
pub(super) fn folders(arguments: &[Word], places: &Places) -> Places {
    let Some((options, _)) = leading(arguments, &ANY) else {
        return vec![None];
    };
    let mut places = places.clone();
    for given in options.iter().filter(|given| given.name == "C") {
        let folder = given.value.as_ref().and_then(Word::known);
        for place in &mut places {
            *place = place.take().zip(folder).map(|(from, to)| from.join(to));
        }
    }
    places
}

/// The environment that keeps a read-only `git` from running what it is not asked
/// to. It is added to what the line runs with.
pub(crate) fn hardened_git_env() -> Vec<(String, String)> {
    // The settings already there keep their numbers.
    let given = std::env::var("GIT_CONFIG_COUNT")
        .ok()
        .and_then(|count| count.parse::<usize>().ok())
        .unwrap_or_default();
    let mut variables = vec![
        (
            "GIT_CONFIG_COUNT".to_owned(),
            (given + SETTINGS.len()).to_string(),
        ),
        // Fetching what is missing runs whatever connects to the remote.
        ("GIT_NO_LAZY_FETCH".to_owned(), "1".to_owned()),
        // Reading the state of the files would otherwise write it down.
        ("GIT_OPTIONAL_LOCKS".to_owned(), "0".to_owned()),
    ];
    for (index, (key, value)) in SETTINGS.iter().enumerate() {
        let index = given + index;
        variables.push((format!("GIT_CONFIG_KEY_{index}"), (*key).to_owned()));
        variables.push((format!("GIT_CONFIG_VALUE_{index}"), (*value).to_owned()));
    }
    variables
}

/// Whether nothing `git` reads in `folder` names a program it would run, or can be
/// changed to by the line's commands.
pub(super) fn trusts(folder: &Path, around: &Surroundings, tools: &Tools<'_>) -> bool {
    let Some(git) = tools.real("git") else {
        return false;
    };
    let folder = &resolve_links(folder);
    // Git takes a folder in here for a repository of its own, with its own
    // configuration, even where it is told to use only the ones it is pointed to.
    if folder.iter().any(|part| part.eq_ignore_ascii_case(".git")) {
        return false;
    }
    let root = folder
        .ancestors()
        .find(|above| above.join(".git").exists())
        .unwrap_or(folder);
    // Each repository inside this one has a configuration of its own.
    if root.join(".gitmodules").exists() || std::env::var_os("GIT_EXTERNAL_DIFF").is_some() {
        return false;
    }
    let Some(settings) = configured(&git, folder, LIMIT) else {
        return false;
    };
    let own = OwnFiles::of(around);
    settings.iter().all(|setting| {
        let Some(file) = setting.file(root) else {
            return true;
        };
        let file = resolve_links(&file);
        let kept = |file: &Path| !tools.can_be_written(file) || own.holds(file);
        kept(&file) && setting.includes(&file, around).is_none_or(|it| kept(&it))
    }) && settings
        .iter()
        .all(|setting| !setting.runs_something(tools, root))
}

/// The files of a repository's own configuration, which the sandbox does not let a
/// command write.
struct OwnFiles {
    checkout: PathBuf,
    /// Where the checkout's `.git` points, when it is a file.
    elsewhere: Option<PathBuf>,
}

impl OwnFiles {
    fn of(around: &Surroundings) -> Self {
        let checkout = resolve_links(&around.checkout);
        let elsewhere = std::fs::read_to_string(checkout.join(".git"))
            .ok()
            .and_then(|text| {
                let folder = text.strip_prefix("gitdir:")?.trim().to_owned();
                Some(resolve_links(&checkout.join(folder)))
            });
        Self {
            checkout,
            elsewhere,
        }
    }

    fn holds(&self, file: &Path) -> bool {
        let named = file
            .file_name()
            .is_some_and(|name| name == "config" || name == "config.worktree");
        let inside = |file: &Path| {
            file.strip_prefix(&self.checkout).is_ok_and(|rest| {
                rest.parent().is_some_and(|folder| {
                    folder
                        .iter()
                        .any(|part| part.to_string_lossy().ends_with(".git"))
                })
            })
        };
        named && (inside(file) || file.parent() == self.elsewhere.as_deref())
    }
}

/// One setting, and where it was read from.
#[derive(Debug, PartialEq, Eq)]
struct Setting {
    origin: String,
    /// The key, with its section and its name in lower case.
    key: String,
    value: String,
}

impl Setting {
    /// The file that holds it. Git names one in the repository from its root.
    fn file(&self, root: &Path) -> Option<PathBuf> {
        let file = self.origin.strip_prefix("file:")?;
        Some(root.join(file))
    }

    /// The file it includes, whether or not that is there.
    fn includes(&self, file: &Path, around: &Surroundings) -> Option<PathBuf> {
        let included = self.key == "include.path"
            || self.key.starts_with("includeif.") && self.key.ends_with(".path");
        if !included {
            return None;
        }
        let path = match self.value.strip_prefix("~/") {
            Some(rest) => around.home.as_deref()?.join(rest),
            None => file.parent()?.join(&self.value),
        };
        Some(resolve_links(&path))
    }

    /// Whether one of the read-only subcommands would run a program for it, in the
    /// repository at `root`.
    fn runs_something(&self, tools: &Tools<'_>, root: &Path) -> bool {
        let (section, rest) = self.key.split_once('.').unwrap_or((&self.key, ""));
        let (name, variable) = rest.rsplit_once('.').unwrap_or(("", rest));
        let off = matches!(
            self.value.to_ascii_lowercase().as_str(),
            "" | "0" | "no" | "off" | "false"
        );
        match (section, variable) {
            ("diff", "external") => name.is_empty() && !self.value.is_empty(),
            ("diff", "command" | "textconv") => true,
            ("filter", "clean" | "smudge" | "process") => {
                let harmless = || tools.real("git-lfs").is_some() || tools.absent("git-lfs", root);
                !(name == "lfs" && is_lfs(&self.value) && harmless())
            }
            // A newer git runs these beside the hooks of a repository.
            ("hook", "command") => true,
            // Programs of Git LFS itself.
            ("lfs", "clean" | "smudge" | "path") => true,
            ("log", "showsignature") => !off,
            ("format", "pretty") | ("pretty", _) => names_signature(&self.value),
            // It merges again to show what a merge changed.
            ("log", "diffmerges") => self.value.starts_with('r'),
            // What is missing would be fetched, or would be an error.
            ("extensions", "partialclone") => true,
            ("remote", "promisor") => !off,
            // These read inside the repositories within this one.
            ("diff", "submodule") => self.value != "short",
            ("status", "submodulesummary") => !off,
            ("submodule", "ignore") => true,
            ("core", "worktree") => true,
            _ => false,
        }
    }
}

/// Whether a filter is one `git lfs install` sets up.
fn is_lfs(command: &str) -> bool {
    matches!(
        command,
        "git-lfs clean -- %f"
            | "git-lfs smudge -- %f"
            | "git-lfs smudge --skip -- %f"
            | "git-lfs filter-process"
            | "git-lfs filter-process --skip"
    )
}

/// Everything git is configured with in `folder`. `None` when it does not say in
/// time.
fn configured(git: &Path, folder: &Path, limit: Duration) -> Option<Vec<Setting>> {
    let mut child = Command::new(git)
        .args(["config", "--list", "--show-origin", "--includes", "-z"])
        .current_dir(folder)
        .envs(hardened_git_env())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut output = child.stdout.take()?;
    let reading = std::thread::spawn(move || {
        let mut text = Vec::new();
        output.read_to_end(&mut text).map(|_| text)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(1));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let text = String::from_utf8(reading.join().ok()?.ok()?).ok()?;
    settings(&text)
}

/// Read what `git config --list --show-origin -z` prints.
fn settings(text: &str) -> Option<Vec<Setting>> {
    let mut parts = text.split_terminator('\0');
    let mut settings = Vec::new();
    while let Some(origin) = parts.next() {
        let entry = parts.next()?;
        // One without a value counts as true.
        let (key, value) = entry.split_once('\n').unwrap_or((entry, "true"));
        settings.push(Setting {
            origin: origin.to_owned(),
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }
    Some(settings)
}

/// Each option that takes the next word for its value, with its subcommand.
#[cfg(test)]
pub(super) fn with_a_word_of_their_own() -> Vec<(&'static str, String)> {
    let options = |grammar: &Grammar| {
        let letters = grammar.valued.chars().map(|letter| format!("-{letter}"));
        let long = grammar.long.split_whitespace();
        let long = long.filter_map(|name| Some(format!("--{}", name.strip_suffix('=')?)));
        letters.chain(long).collect::<Vec<_>>()
    };
    let commands = COMMANDS.iter();
    commands
        .flat_map(|(name, grammar)| options(grammar).into_iter().map(move |it| (*name, it)))
        .collect()
}

/// The subcommands on the read-only list.
pub(super) fn names() -> impl Iterator<Item = String> {
    COMMANDS.iter().map(|(name, _)| format!("git {name}"))
}

#[cfg(test)]
mod tests;
