//! Running git for the owner without running what a repository names.
//!
//! A repository's own configuration can name programs for git to run. An unpacked archive
//! brings one that nobody has looked at, and a command of the model can put a whole
//! repository inside the project. So git runs for Servo with no hook, no file watcher, and
//! no filter that is configured anywhere but in the owner's own configuration.

use std::collections::BTreeSet;
use std::path::Path;

use super::{Checkout, Refusal, With, run_git_with};

/// What every git here is told, whatever it does.
const SETTINGS: [(&str, &str); 6] = [
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("log.showSignature", "false"),
    ("maintenance.auto", "false"),
    // A repository inside this one has a configuration of its own, which nothing said here
    // reaches.
    ("diff.ignoreSubmodules", "dirty"),
    ("submodule.recurse", "false"),
];

/// What keeps git from fetching an object that is missing, which runs what connects to the
/// remote.
pub(super) const OFFLINE: [(&str, &str); 2] =
    [("GIT_ALLOW_PROTOCOL", ""), ("GIT_NO_LAZY_FETCH", "1")];

/// The commands that `git lfs install` gives its filter.
const LFS: [&str; 5] = [
    "git-lfs clean -- %f",
    "git-lfs smudge -- %f",
    "git-lfs smudge --skip -- %f",
    "git-lfs filter-process",
    "git-lfs filter-process --skip",
];

/// The environment that gives git `settings`, after the ones it has from there already.
fn configured<'a>(settings: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<(String, String)> {
    let given = std::env::var("GIT_CONFIG_COUNT")
        .ok()
        .and_then(|count| count.parse::<usize>().ok())
        .unwrap_or_default();
    let mut count = given;
    let mut env = Vec::new();
    for (key, value) in settings {
        env.push((format!("GIT_CONFIG_KEY_{count}"), key.to_owned()));
        env.push((format!("GIT_CONFIG_VALUE_{count}"), value.to_owned()));
        count += 1;
    }
    env.push(("GIT_CONFIG_COUNT".to_owned(), count.to_string()));
    env
}

fn offline() -> impl Iterator<Item = (String, String)> {
    OFFLINE
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
}

/// The environment for a git that only reads refs, commits, and settings.
pub(super) fn reading() -> Vec<(String, String)> {
    let mut env = configured(SETTINGS);
    env.extend(offline());
    env
}

/// The environment for a git that reads or writes files, and what is turned off in it.
#[derive(Debug, Default)]
pub(super) struct Guard {
    pub(super) env: Vec<(String, String)>,
    /// The filters that are turned off.
    off: BTreeSet<String>,
}

impl Guard {
    /// Look at what git is configured with in each of `dirs`.
    pub(super) fn of(dirs: &[&Path]) -> Result<Self, Refusal> {
        let mut settings = Vec::new();
        for dir in dirs {
            let env = reading();
            let args = [
                "config",
                "--list",
                "--show-scope",
                "--show-origin",
                "--includes",
                "-z",
            ];
            let with = With {
                env: &borrowed(&env),
                ..With::default()
            };
            let (listed, _) = run_git_with(dir, &args, with)?.map_err(Refusal::new)?;
            settings.extend(parse(&String::from_utf8_lossy(&listed)));
        }
        Ok(Self::from_settings(&settings))
    }

    fn from_settings(settings: &[Setting]) -> Self {
        let connects = settings
            .iter()
            .any(|setting| !setting.owners && setting.connects());
        let mut off = BTreeSet::new();
        let mut hooks = BTreeSet::new();
        for setting in settings {
            match (setting.section(), setting.name(), setting.variable()) {
                // Git LFS connects to a server itself, with whatever is set for that.
                ("filter", Some("lfs"), _) if connects => {
                    off.insert("lfs".to_owned());
                }
                ("filter", Some(name), "clean" | "smudge" | "process")
                    if !(setting.owners
                        || name == "lfs" && LFS.contains(&setting.value.as_str())) =>
                {
                    off.insert(name.to_owned());
                }
                // A newer git has these beside the hooks of `core.hooksPath`.
                ("hook", Some(name), _) => {
                    hooks.insert(name.to_owned());
                }
                _ => {}
            }
        }
        let filters = off.iter().flat_map(|name| {
            [
                ("clean", ""),
                ("smudge", ""),
                ("process", ""),
                ("required", "false"),
            ]
            .map(|(variable, value)| (format!("filter.{name}.{variable}"), value))
        });
        let hooks = hooks
            .iter()
            .map(|name| (format!("hook.{name}.enabled"), "false"));
        let more: Vec<(String, &str)> = filters.chain(hooks).collect();
        let more = more.iter().map(|(key, value)| (key.as_str(), *value));
        let mut env = configured(SETTINGS.into_iter().chain(more));
        if connects {
            env.extend(offline());
        }
        Self { env, off }
    }

    /// Refuse to write the files of `dir`'s repository when a filter they need is off: they
    /// would not have the contents that the owner expects.
    pub(super) fn can_write(&self, dir: &Path) -> Result<(), Refusal> {
        let uses_lfs = || {
            Checkout::detect(dir).is_some_and(|checkout| checkout.common_dir.join("lfs").is_dir())
        };
        let needed = self.off.iter().find(|name| *name != "lfs" || uses_lfs());
        match needed.map(String::as_str) {
            None => Ok(()),
            Some("lfs") => Err(Refusal::hinted(
                "Git LFS would run a program that this repository's own git config names",
                "move that setting to your own config with git config --global, or run git \
                 yourself",
            )),
            Some(name) => Err(Refusal::hinted(
                format!(
                    "the git filter {name} is set in this repository's own git config, and \
                     servo does not run it"
                ),
                "set it in your own config with git config --global, or run git yourself",
            )),
        }
    }
}

pub(super) fn borrowed(env: &[(String, String)]) -> Vec<(&str, &str)> {
    env.iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

/// One setting, as git lists it.
#[derive(Debug)]
struct Setting {
    /// Whether it is from the system's or the owner's configuration, or from what Servo was
    /// started with.
    owners: bool,
    /// The key, with its section and its variable in lower case.
    key: String,
    value: String,
}

impl Setting {
    fn section(&self) -> &str {
        self.key.split_once('.').map_or(&*self.key, |(it, _)| it)
    }

    fn variable(&self) -> &str {
        self.key.rsplit_once('.').map_or("", |(_, it)| it)
    }

    /// What is between the two.
    fn name(&self) -> Option<&str> {
        let (_, rest) = self.key.split_once('.')?;
        rest.rsplit_once('.').map(|(name, _)| name)
    }

    /// Whether it can have a program run when git, or Git LFS, connects to a server.
    fn connects(&self) -> bool {
        match (self.section(), self.variable()) {
            ("core", "sshcommand" | "gitproxy" | "askpass") => true,
            ("credential" | "protocol", _) => true,
            ("remote", "uploadpack" | "receivepack" | "vcs") => true,
            ("lfs", variable) => !matches!(
                variable,
                "access" | "locksverify" | "pushurl" | "repositoryformatversion" | "url"
            ),
            // What it includes can differ in the worktree that git goes on in.
            ("includeif", _) => true,
            _ => false,
        }
    }
}

/// The settings that `git config --list --show-scope --show-origin -z` printed.
fn parse(listed: &str) -> Vec<Setting> {
    let mut fields = listed.split('\0');
    let mut settings = Vec::new();
    while let (Some(scope), Some(_origin), Some(setting)) =
        (fields.next(), fields.next(), fields.next())
    {
        let (key, value) = setting.split_once('\n').unwrap_or((setting, ""));
        settings.push(Setting {
            owners: matches!(scope, "system" | "global" | "command"),
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }
    settings
}

#[cfg(test)]
mod tests;
