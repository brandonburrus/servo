//! The scripts that a project's own files name, such as those of a `package.json`.
//!
//! Each file is only read as text. Nothing of the project runs to list them, so what only a
//! program can say, such as the tasks of Gradle, is not here. Every command is one that a
//! person could type in the folder it belongs to.

mod made;
mod run;
mod tools;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;
use servo_agent_core::parse_jsonc;
use servo_agent_plugin_sdk::protocol::rpc::Script;

/// Where the scripts are that a project shares from the app.
pub(crate) const SHARED: &str = ".servo/scripts.json";

/// The most files with scripts that are read, those nearest to the top first.
const FILES_MOST: usize = 100;
/// The most scripts of a project.
const SCRIPTS_MOST: usize = 1_000;
/// The longest command.
const COMMAND_MOST: usize = 8 * 1024;
/// As much of what a script does is said.
const DOES_MOST: usize = 200;

/// A script as its file has it.
#[derive(Debug, Default, PartialEq, Eq)]
struct Found {
    name: String,
    command: String,
    does: String,
    /// The folder that it runs in, from the one its file is for.
    folder: String,
}

impl Found {
    fn new(name: &str, command: String, does: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            command,
            does: does.into(),
            folder: String::new(),
        }
    }
}

/// What a reader has beside the text of its file.
struct Beside<'a> {
    /// The path of the file, from `folder` on.
    path: &'a str,
    /// The folder that the file is for, empty for the project itself.
    folder: &'a str,
    /// The names of the files in each folder.
    names: &'a BTreeMap<&'a str, HashSet<&'a str>>,
}

impl Beside<'_> {
    /// Whether the folder or one above it has a file called `name`, such as a lock file.
    fn has_above(&self, name: &str) -> bool {
        let mut folder = self.folder;
        loop {
            if self.names.get(folder).is_some_and(|all| all.contains(name)) {
                return true;
            }
            if folder.is_empty() {
                return false;
            }
            folder = split(folder).0;
        }
    }
}

type Reader = fn(&str, &Beside<'_>) -> Option<Vec<Found>>;

/// One kind of file. Of `paths`, which are from the folder it is for on, a folder's first one
/// counts, as it does for the program that it belongs to.
struct Kind {
    paths: &'static [&'static str],
    reader: Reader,
}

/// In the order that one folder's are listed in.
const KINDS: &[Kind] = &[
    kind(&[SHARED], run::shared),
    kind(&["package.json"], tools::package),
    kind(&["deno.json", "deno.jsonc"], tools::deno),
    kind(
        &[
            "Taskfile.yml",
            "taskfile.yml",
            "Taskfile.yaml",
            "taskfile.yaml",
            "Taskfile.dist.yml",
            "taskfile.dist.yml",
            "Taskfile.dist.yaml",
            "taskfile.dist.yaml",
        ],
        tools::taskfile,
    ),
    kind(&["GNUmakefile", "makefile", "Makefile"], made::makefile),
    kind(&["justfile", ".justfile", "Justfile"], made::justfile),
    kind(
        &[
            "mise.toml",
            ".mise.toml",
            "mise/config.toml",
            ".mise/config.toml",
            ".config/mise.toml",
            ".config/mise/config.toml",
        ],
        tools::mise,
    ),
    kind(&["pyproject.toml"], tools::pyproject),
    kind(&["pixi.toml"], tools::pixi),
    kind(&["composer.json"], tools::composer),
    kind(&[".cargo/config.toml", ".cargo/config"], tools::cargo),
    kind(&["Makefile.toml"], tools::cargo_make),
    kind(&["Procfile.dev"], made::procfile),
    kind(&["Procfile"], made::procfile),
    kind(
        &[".github/github-app.yml", ".github/copilot-desktop.yml"],
        run::github,
    ),
    kind(
        &[".conductor/settings.toml", "conductor.json"],
        run::conductor,
    ),
    kind(&[".vscode/tasks.json"], run::vscode),
    kind(&[".zed/tasks.json"], run::zed),
];

/// The folders whose files each have scripts, and how those files end.
const FOLDERS: &[(&str, &str, Reader)] = &[
    ("mise-tasks/", "", tools::mise_file),
    (".mise-tasks/", "", tools::mise_file),
    ("mise/tasks/", "", tools::mise_file),
    (".mise/tasks/", "", tools::mise_file),
    (".config/mise/tasks/", "", tools::mise_file),
    (".codex/environments/", ".toml", run::codex),
];

const fn kind(paths: &'static [&'static str], reader: Reader) -> Kind {
    Kind { paths, reader }
}

/// The scripts in `files`, which are paths from the project on. `read` gives the text of one.
pub(crate) fn list(files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Vec<Script> {
    let mut names: BTreeMap<&str, HashSet<&str>> = BTreeMap::new();
    for file in files {
        let (folder, name) = split(file);
        names.entry(folder).or_default().insert(name);
    }
    let mut all = Vec::new();
    for (file, folder, reader) in sources(files).into_iter().take(FILES_MOST) {
        let beside = Beside {
            path: file
                .strip_prefix(folder)
                .unwrap_or(file)
                .trim_start_matches('/'),
            folder,
            names: &names,
        };
        let Some(found) = read(file).and_then(|text| reader(&text, &beside)) else {
            continue;
        };
        let mut known = HashSet::new();
        for mut found in found {
            // Two programs can have one of the same name in one file.
            if known.contains(&found.name) {
                found.name.clone_from(&found.command);
            }
            if !is_fit(&found) || !known.insert(found.name.clone()) {
                continue;
            }
            let Some(folder) = joined(folder, &found.folder) else {
                continue;
            };
            let does = match first_line(&found.does) {
                "" => first_line(&found.command),
                does => does,
            };
            let does = does.chars().take(DOES_MOST).collect();
            let script = Script::new(found.name, found.command, does, file.to_owned());
            all.push(script.with_folder(folder));
            if all.len() == SCRIPTS_MOST {
                return all;
            }
        }
    }
    all
}

/// The files to read, each with the folder it is for, those nearest to the top first.
fn sources(files: &[String]) -> Vec<(&str, &str, Reader)> {
    let mut found: BTreeMap<(usize, &str, usize, usize, &str), Reader> = BTreeMap::new();
    for file in files {
        let depth = |folder: &str| match folder {
            "" => 0,
            _ => 1 + folder.matches('/').count(),
        };
        for (order, kind) in KINDS.iter().enumerate() {
            for (place, path) in kind.paths.iter().enumerate() {
                if let Some(folder) = folder_of(file, path) {
                    let key = (depth(folder), folder, order, place, file.as_str());
                    found.insert(key, kind.reader);
                }
            }
        }
        for (order, (path, ending, reader)) in FOLDERS.iter().enumerate() {
            let at = match file.starts_with(path) {
                true => Some(0),
                false => file.find(&format!("/{path}")),
            };
            if let Some(at) = at.filter(|_| file.ends_with(ending)) {
                let folder = &file[..at];
                let key = (depth(folder), folder, KINDS.len() + order, 0, file.as_str());
                found.insert(key, *reader);
            }
        }
    }
    let mut last = None;
    let mut all = Vec::new();
    for ((_, folder, order, _, file), reader) in found {
        // The program reads only the first of its files.
        if order < KINDS.len() && last == Some((folder, order)) {
            continue;
        }
        last = Some((folder, order));
        all.push((file, folder, reader));
    }
    all
}

/// The folder that `file` is at `path` of.
fn folder_of<'a>(file: &'a str, path: &str) -> Option<&'a str> {
    let above = file.strip_suffix(path)?;
    match above.strip_suffix('/') {
        Some(folder) => Some(folder),
        None => above.is_empty().then_some(""),
    }
}

/// What is in a JSON file, in the order that it has. Only one with comments is sorted.
pub(crate) fn json(text: &str) -> Option<Value> {
    let plain = serde_json::from_str(text).ok();
    plain.or_else(|| parse_jsonc(text).ok()?)
}

/// The folder of `path`, and its name there.
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// `path` from `folder` on, unless it leads out of the project.
fn joined(folder: &str, path: &str) -> Option<String> {
    if path.starts_with(['/', '~']) || path.contains('$') {
        return None;
    }
    let mut names: Vec<&str> = folder.split('/').filter(|name| !name.is_empty()).collect();
    for name in path.split('/') {
        match name {
            "" | "." => {}
            ".." => drop(names.pop()?),
            name => names.push(name),
        }
    }
    Some(names.join("/"))
}

/// Whether it can be shown and typed as what it is.
fn is_fit(found: &Found) -> bool {
    let is_plain = |text: &str| {
        !text
            .chars()
            .any(|it| (it.is_control() && !"\n\t".contains(it)) || is_unseen(it))
    };
    !found.name.trim().is_empty()
        && found.name.chars().count() <= DOES_MOST
        && !found.name.contains('\n')
        && !found.command.trim().is_empty()
        && found.command.len() <= COMMAND_MOST
        && is_plain(&found.name)
        && is_plain(&found.command)
        && is_plain(&found.folder)
}

/// Whether it takes no room or turns the order of what is shown, so that something else would run
/// than what a person reads.
fn is_unseen(it: char) -> bool {
    matches!(it, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

fn first_line(text: &str) -> &str {
    let mut lines = text.lines().map(str::trim);
    lines.find(|line| !line.is_empty()).unwrap_or_default()
}

/// `program` with `name` as its last word. One that it would take for an option has none.
fn named(program: &str, name: &str) -> Option<String> {
    (!name.starts_with('-') && !name.is_empty()).then(|| format!("{program} {}", quoted(name)))
}

/// `word` as every shell reads it as one, fish too, for which a backslash in quotes is not one.
fn quoted(word: &str) -> String {
    let is_plain = |it: char| it.is_ascii_alphanumeric() || "_@%+:,./-".contains(it);
    if !word.is_empty() && word.chars().all(is_plain) {
        return word.to_owned();
    }
    let inside = word.chars().map(|it| match it {
        '\'' => "'\\''".to_owned(),
        '\\' => "'\\\\'".to_owned(),
        it => it.to_string(),
    });
    format!("'{}'", inside.collect::<String>())
}
