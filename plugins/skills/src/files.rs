//! The commands that Claude Code keeps as files: `.claude/commands` in the project, and the
//! same folder in the owner's home.
//!
//! Each Markdown file is a prompt that a person sends with its name, and a folder is a part of
//! that name: `db/migrate.md` is `/db:migrate`. The model is not told of them.

use std::collections::{HashSet, btree_map::Entry};
use std::fs;
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::CommandSpec;
use servo_agent_plugin_sdk::packages::plain_name;

use crate::catalog::{Catalog, Scope, Shadowed, Skipped, read_text};
use crate::settings::Dirs;
use crate::skill::parse_packaged;

/// Where the files are, from the project's root and from the home.
pub const FOLDER: &str = ".claude/commands";
/// What the folder is called that the files of a project have to be in.
pub(crate) const PROJECT: &str = "project";
/// How deep folders are searched, and how many files are read.
const MOST_FOLDERS: usize = 8;
const MOST_FILES: usize = 2_000;

/// One file that is a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommandFile {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) argument_hint: Option<String>,
    pub(crate) file: PathBuf,
    /// The folder that what the file leads to has to be in, when it is a project's.
    pub(crate) within: Option<PathBuf>,
}

/// What the folders have.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CommandFiles {
    /// Sorted by name.
    pub(crate) found: Vec<CommandFile>,
    /// Those whose name something else has.
    pub(crate) shadowed: Vec<Shadowed>,
    pub(crate) skipped: Vec<Skipped>,
    /// How many the project has, when it is not trusted.
    pub(crate) withheld: usize,
}

/// Find the commands of `dirs`, less those whose name a skill of `catalog` has, or a command of
/// an Agent Plugin. The project's come before the owner's.
pub(crate) fn discover(dirs: &Dirs, catalog: &Catalog) -> CommandFiles {
    let mut files = CommandFiles::default();
    let root = dirs.project_root.as_deref();
    let project = root.map(|root| (Scope::Project, root));
    let home = dirs.home.as_deref().map(|home| (Scope::Global, home));
    let mut by_name = std::collections::BTreeMap::new();
    let mut seen = HashSet::new();
    for (scope, parent) in project.into_iter().chain(home) {
        let mut found = Vec::new();
        markdown_below(&parent.join(FOLDER), &mut Vec::new(), &mut found);
        // The project can be the home, whose files are the owner's own.
        found.retain(|(file, _)| fs::canonicalize(file).is_ok_and(|real| !seen.contains(&real)));
        if scope == Scope::Project && !dirs.project_trusted {
            let of_home = home.is_some_and(|(_, home)| home == parent);
            files.withheld = if of_home { 0 } else { found.len() };
            continue;
        }
        seen.extend(
            found
                .iter()
                .filter_map(|(file, _)| fs::canonicalize(file).ok()),
        );
        let within = (scope == Scope::Project).then(|| parent.to_path_buf());
        for (file, folders) in found {
            let command = match read(&file, &folders, within.as_deref()) {
                Ok(command) => command,
                Err(problem) => {
                    files.skipped.push(Skipped { dir: file, problem });
                    continue;
                }
            };
            let lost = |by: &Path| Shadowed {
                name: command.name.clone(),
                scope,
                dir: command.file.clone(),
                by: by.to_path_buf(),
                model_invocable: false,
            };
            if let Some(by) = holder(dirs, catalog, &command.name) {
                files.shadowed.push(lost(&by));
                continue;
            }
            match by_name.entry(command.name.clone()) {
                Entry::Occupied(winner) => {
                    let winner: &CommandFile = winner.get();
                    files.shadowed.push(lost(&winner.file));
                }
                Entry::Vacant(place) => {
                    place.insert(command);
                }
            }
        }
    }
    files.found = by_name.into_values().collect();
    files
}

/// What else a person runs with `/<name>` here, as the folder it is in.
fn holder(dirs: &Dirs, catalog: &Catalog, name: &str) -> Option<PathBuf> {
    let skill = catalog.find(name).filter(|skill| skill.user_invocable);
    let packaged = || {
        let mut packages = dirs.packages.iter();
        let has = packages.find(|it| it.commands.iter().any(|command| command.name == name));
        has.map(|package| package.root.clone())
    };
    skill.map(|skill| skill.dir.clone()).or_else(packaged)
}

fn read(file: &Path, folders: &[String], within: Option<&Path>) -> Result<CommandFile, String> {
    let name = name_of(file, folders).ok_or(
        "its name cannot be typed as a command: use lower-case letters, digits, and hyphens, \
         starting with a letter and at most 32 characters",
    )?;
    let parsed = parse_packaged(&name, &read_text(file, within.map(|root| (root, PROJECT)))?)?;
    Ok(CommandFile {
        name,
        description: parsed.description,
        argument_hint: parsed.argument_hint,
        file: file.to_path_buf(),
        within: within.map(Path::to_path_buf),
    })
}

/// What is typed for `file`, which was found in `folders`.
fn name_of(file: &Path, folders: &[String]) -> Option<String> {
    let last = file.file_stem()?.to_str()?;
    if folders.is_empty() {
        let name = plain_name(last, "");
        let name = name.trim_matches('-');
        return CommandSpec::is_valid_spelling(name).then(|| name.to_owned());
    }
    let parts = folders.iter().map(String::as_str).chain([last]);
    let parts = parts.map(|part| plain_name(part, "._").trim_matches(['-', '.']).to_owned());
    let name = parts.collect::<Vec<_>>().join(":");
    CommandSpec::is_valid_packaged_spelling(&name).then_some(name)
}

/// The Markdown files in `folder` and below it, each with the folders between them, in order.
fn markdown_below(
    folder: &Path,
    folders: &mut Vec<String>,
    found: &mut Vec<(PathBuf, Vec<String>)>,
) {
    if folders.len() > MOST_FOLDERS {
        return;
    }
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut entries: Vec<_> = entries
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let (path, name) = (entry.path(), entry.file_name());
        // A link to a folder above would never end, so no link to a folder is followed.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            folders.push(name.to_string_lossy().into_owned());
            markdown_below(&path, folders, found);
            folders.pop();
        } else if path.extension().is_some_and(|ending| ending == "md")
            && path.is_file()
            && found.len() < MOST_FILES
        {
            found.push((path, folders.clone()));
        }
    }
}

#[cfg(test)]
mod tests;
