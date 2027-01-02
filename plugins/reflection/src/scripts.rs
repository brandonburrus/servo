//! The scripts that a project has, and which commands of it a hook could run.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde_json::Value;
use servo_agent_plugin_sdk::CommandHook;
use servo_agent_plugin_sdk::helpers::program;

use crate::always::{self, ROOM};
use crate::upkeep::{git, paths};
use crate::weaken::masked;

/// The most that is told of what a script runs, in characters.
const RUNS: usize = 200;
/// What formats the code of a project that has the file, when that holds the text.
const FORMATTERS: &[(&str, &str, &str)] = &[
    ("Cargo.toml", "", "cargo fmt"),
    ("go.mod", "", "go fmt ./..."),
    ("deno.json", "", "deno fmt"),
    ("ruff.toml", "", "ruff format"),
    ("pyproject.toml", "[tool.ruff", "ruff format"),
    ("pyproject.toml", "[tool.black", "black ."),
];
/// Which program runs the scripts of a `package.json`, by the file that it leaves beside it.
const RUNNERS: &[(&str, &str)] = &[
    ("pnpm-lock.yaml", "pnpm"),
    ("yarn.lock", "yarn"),
    ("bun.lock", "bun"),
    ("bun.lockb", "bun"),
];

/// The names of the scripts that the project has. `None` where they are not known.
#[derive(Default)]
pub(crate) struct Scripts {
    /// Of every `package.json`.
    packages: Option<BTreeSet<String>>,
    /// Of the `Taskfile.yml` at the top, with what each says.
    tasks: Option<BTreeMap<String, String>>,
}

impl Scripts {
    pub(crate) fn of(root: &Path) -> Self {
        Self {
            packages: packages(root),
            tasks: ["Taskfile.yml", "Taskfile.yaml"]
                .iter()
                .find_map(|name| fs::read_to_string(root.join(name)).ok())
                .and_then(|text| tasks(&text)),
        }
    }

    /// Whether the command `line` runs a script that is not there.
    pub(crate) fn lacks(&self, line: &str) -> bool {
        let words: Vec<&str> = line.split_whitespace().collect();
        let (name, is_there) = match *words.as_slice() {
            ["npm" | "pnpm" | "yarn" | "bun", "run", name, ..] => {
                let names = self.packages.as_ref();
                (name, names.map(|names| names.contains(name)))
            }
            ["task", name, ..] => {
                let names = self.tasks.as_ref();
                (name, names.map(|names| names.contains_key(name)))
            }
            _ => return false,
        };
        let is_name = name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ":-_.".contains(c));
        is_name && is_there == Some(false)
    }
}

/// A command that a hook could run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ready {
    pub(crate) command: String,
    /// What the project says that it does.
    pub(crate) runs: Option<String>,
}

/// What a hook could run in `root` that none of `run` does: the commands that are `named` in the
/// instructions, then the scripts at the top of the project, then the formatter of its language.
/// Each is there on this machine.
pub(crate) fn ready<'a>(
    root: &Path,
    scripts: &Scripts,
    named: impl Iterator<Item = &'a str>,
    run: &[CommandHook],
) -> Vec<Ready> {
    let own: Vec<(String, String)> = top_scripts(root)
        .into_iter()
        .chain(
            scripts
                .tasks
                .iter()
                .flatten()
                // Nobody can start one of these by its name.
                .filter(|(_, says)| !says.contains("internal: true"))
                .map(|(name, says)| (format!("task {name}"), says.clone())),
        )
        .collect();
    let named = named.map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "));
    let formats = FORMATTERS.iter().filter_map(|(file, has, line)| {
        let text = fs::read_to_string(root.join(file)).ok()?;
        text.contains(has).then(|| (*line).to_owned())
    });
    let lines: Vec<String> = named
        .chain(own.iter().map(|(line, _)| line.clone()))
        .chain(formats)
        .collect();
    let mut found: Vec<Ready> = Vec::new();
    let mut programs: BTreeMap<String, bool> = BTreeMap::new();
    let mut room = ROOM;
    for command in lines {
        let Ok(hook) = always::hook_of(&command) else {
            continue;
        };
        let runs_already = run
            .iter()
            .any(|it| it.command == hook.command && it.args == hook.args);
        if runs_already
            || found.iter().any(|one| one.command == command)
            || !always::may_run(&command)
            || scripts.lacks(&command)
            || !is_at_the_top(root, &own, &command)
        {
            continue;
        }
        let program = hook.command;
        let is_there = programs.entry(program).or_insert_with_key(|program| {
            let path = Path::new(program);
            match path.is_absolute() {
                true => path.is_file(),
                false => program::find(program, root).is_ok(),
            }
        });
        if !*is_there {
            continue;
        }
        let says = own.iter().find(|(line, _)| *line == command);
        let runs = says.map(|(_, says)| crate::line(&masked(says), RUNS));
        let length = command.len() + runs.as_ref().map_or(0, String::len);
        let Some(left) = room.checked_sub(length) else {
            break;
        };
        room = left;
        found.push(Ready { command, runs });
    }
    found
}

/// Whether what `command` names is there for one that runs in `root`, and not in a folder of it.
fn is_at_the_top(root: &Path, own: &[(String, String)], command: &str) -> bool {
    let words: Vec<&str> = command.split_whitespace().collect();
    if let ["npm" | "pnpm" | "yarn" | "bun", "run", name, ..] = *words.as_slice() {
        let is_it = |line: &str| line.split_whitespace().nth(2) == Some(name);
        return own
            .iter()
            .any(|(line, _)| !line.starts_with("task ") && is_it(line));
    }
    let arguments = words[1..].join(" ");
    paths(&arguments).all(|path| root.join(path).exists())
}

/// `line` of a task without the value of a variable that it sets.
fn without_value(line: &str) -> String {
    let name = line.trim().split_once(':').map(|(name, _)| name);
    let is_variable = |name: &&str| {
        name.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            && !name.is_empty()
    };
    match name.filter(is_variable) {
        Some(name) => format!("{name}: \u{2026}"),
        None => line.to_owned(),
    }
}

/// The scripts of the `package.json` at the top, as the command that runs each and what it says.
fn top_scripts(root: &Path) -> Vec<(String, String)> {
    let text = fs::read_to_string(root.join("package.json")).unwrap_or_default();
    let package: Value = serde_json::from_str(&text).unwrap_or_default();
    let runner = RUNNERS.iter().find(|(file, _)| root.join(file).exists());
    let runner = runner.map_or("npm", |(_, runner)| runner);
    let scripts = package["scripts"].as_object().into_iter().flatten();
    let scripts = scripts.filter_map(|(name, says)| {
        let says = says.as_str()?.to_owned();
        Some((format!("{runner} run {name}"), says))
    });
    scripts.collect()
}

fn packages(root: &Path) -> Option<BTreeSet<String>> {
    let tracked = git(root, ["ls-files", "-z"]).unwrap_or_else(|| "package.json".to_owned());
    let files = tracked.split('\0');
    let files = files.filter(|path| path.rsplit('/').next() == Some("package.json"));
    let mut names = None;
    for file in files {
        let text = fs::read_to_string(root.join(file)).ok()?;
        let package: Value = serde_json::from_str(&text).ok()?;
        let scripts = package["scripts"].as_object();
        let names: &mut BTreeSet<String> = names.get_or_insert_default();
        names.extend(scripts.into_iter().flatten().map(|(name, _)| name.clone()));
    }
    names
}

/// The names under `tasks:`, with what each says. `None` when some can come from elsewhere or
/// have another name.
fn tasks(text: &str) -> Option<BTreeMap<String, String>> {
    let elsewhere = |line: &str| {
        let line = line.trim_start();
        line.starts_with("includes:") || line.starts_with("aliases:")
    };
    if text.lines().any(elsewhere) {
        return None;
    }
    let after = text.lines().skip_while(|line| line.trim_end() != "tasks:");
    let inside = after
        .skip(1)
        .take_while(|line| line.trim().is_empty() || line.starts_with([' ', '#']));
    let is_text = |line: &&str| {
        let line = line.trim_start();
        !line.is_empty() && !line.starts_with('#')
    };
    let lines: Vec<&str> = inside.filter(is_text).collect();
    let indent = |line: &str| line.len() - line.trim_start().len();
    let first = indent(lines.first()?);
    let blocks = lines.chunk_by(|_, next| indent(next) != first);
    let named = blocks.map(|block| {
        let line = block[0].trim();
        let (name, rest) = match line.strip_prefix(['\'', '"']) {
            Some(quoted) => quoted.split_once(['\'', '"'])?,
            // A name can have a colon in it, and the last one ends it.
            None => line.split_once(": ").unwrap_or((line, "")),
        };
        let name = name.trim_end_matches(':');
        let rest = rest.trim_start_matches(':');
        let lines = block[1..].iter().map(|line| without_value(line));
        let says: Vec<String> = [rest.to_owned()].into_iter().chain(lines).collect();
        let says = says.join(" ");
        let says = says.split_whitespace().collect::<Vec<_>>().join(" ");
        (!name.contains('*')).then(|| (name.to_owned(), says))
    });
    named.collect()
}

#[cfg(test)]
mod tests;
