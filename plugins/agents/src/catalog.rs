//! Finding definition files: which directories are searched, which file wins a name,
//! and what is left out and why.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use crate::definition::{self, Definition};
use crate::settings::Dirs;

/// The most a definition file may weigh. This only stops a file that is not a
/// definition, or is hostile, from being read whole.
const FILE_MAX_BYTES: u64 = 1024 * 1024;

/// A definition passed over because an earlier one has its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shadowed {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    /// The file that has the name.
    pub(crate) by: PathBuf,
}

/// A file or a directory that could not be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Skipped {
    pub(crate) path: PathBuf,
    pub(crate) problem: String,
}

/// A file that is not a definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ignored {
    pub(crate) path: PathBuf,
    pub(crate) problem: String,
    /// What it calls itself, when that much of it can be read.
    pub(crate) name: Option<String>,
}

/// Project definitions that exist but were not read, because the project is not
/// trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Withheld {
    pub(crate) root: PathBuf,
    pub(crate) found: usize,
}

/// Every definition a session can start an agent from, and what was left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Catalog {
    /// Sorted by name.
    pub(crate) definitions: Vec<Definition>,
    pub(crate) shadowed: Vec<Shadowed>,
    pub(crate) skipped: Vec<Skipped>,
    /// Files that are not definitions. Notes and files for other tools live in the same
    /// directories, so this is only said when one is asked for by name.
    pub(crate) ignored: Vec<Ignored>,
    pub(crate) withheld: Option<Withheld>,
}

impl Catalog {
    pub(crate) fn find(&self, name: &str) -> Option<&Definition> {
        self.definitions
            .iter()
            .find(|definition| definition.name == name)
    }

    /// The file that is not a definition and calls itself `name`, or is `name.md` or
    /// `name.agent.md`.
    pub(crate) fn ignored(&self, name: &str) -> Option<&Ignored> {
        let stem = |ignored: &Ignored| {
            let stem = ignored.path.file_stem()?.to_str()?;
            Some(stem.strip_suffix(".agent").unwrap_or(stem) == name)
        };
        self.ignored
            .iter()
            .find(|ignored| ignored.name.as_deref() == Some(name))
            .or_else(|| self.ignored.iter().find(|&file| stem(file) == Some(true)))
    }
}

/// The definitions in the folder of a workflow, when `name` is one of them, whether it can be
/// used or not.
pub(crate) fn in_folder(folder: &Path, name: &str) -> Option<Catalog> {
    let own = discover(&Dirs::only(folder.join("agents")));
    (own.find(name).is_some() || own.ignored(name).is_some()).then_some(own)
}

/// Search the directories, project first and then global, each in the order given.
///
/// A name belongs to the first file found with it, also when that file is no use. The same file reached twice,
/// through a link or two listed paths, is one definition and not a conflict. Project
/// directories are only read when the project is trusted: a definition is
/// instructions a session follows.
pub(crate) fn discover(dirs: &Dirs) -> Catalog {
    let mut catalog = Catalog::default();
    let mut seen = HashSet::new();
    let mut by_name: BTreeMap<String, Definition> = BTreeMap::new();

    // A project's file has to be the project's own, because the text it is trusted
    // for is the project's. The user may link theirs from wherever they keep them.
    let root = dirs
        .project_root
        .as_deref()
        .and_then(|root| fs::canonicalize(root).ok());
    let project: &[PathBuf] = if dirs.project_trusted {
        &dirs.project
    } else {
        &[]
    };
    let searches = project
        .iter()
        .map(|dir| (root.as_deref(), dir))
        .chain(dirs.global.iter().map(|dir| (None, dir)));
    for (within, dir) in searches {
        for path in files(dir, &mut catalog.skipped) {
            let text = match open(&path, within) {
                Ok((canonical, _)) if !seen.insert(canonical.clone()) => continue,
                Ok((_, text)) => text,
                Err(problem) => {
                    catalog.skipped.push(Skipped { path, problem });
                    continue;
                }
            };
            match definition::parse(&text, &path) {
                Err(problem) => catalog.ignored.push(Ignored {
                    path,
                    problem,
                    name: definition::name_of(&text),
                }),
                // The name is not passed on to the next file with it: a project's reviewer
                // with a misspelled `read_only` would become the user's, which can write.
                Ok(definition)
                    if !by_name.contains_key(&definition.name)
                        && catalog
                            .ignored
                            .iter()
                            .any(|ignored| ignored.name.as_ref() == Some(&definition.name)) => {}
                Ok(definition) => match by_name.get(&definition.name) {
                    Some(winner) => catalog.shadowed.push(Shadowed {
                        name: definition.name,
                        path,
                        by: winner.path.clone(),
                    }),
                    None => {
                        by_name.insert(definition.name.clone(), definition);
                    }
                },
            }
        }
    }
    for package in &dirs.packages {
        for agent in &package.agents {
            let path = agent.file.clone();
            let read = open(&path, None).and_then(|(_, text)| {
                definition::parse_packaged(&text, &path, &agent.name, package)
            });
            match read {
                Err(problem) => catalog.skipped.push(Skipped { path, problem }),
                // Its name starts with that of its package, so no other file has it.
                Ok(definition) => {
                    by_name.insert(definition.name.clone(), definition);
                }
            }
        }
    }
    catalog.definitions = by_name.into_values().collect();

    if !dirs.project_trusted
        && let Some(root) = &dirs.project_root
    {
        // With the project root at the user's home the two lists overlap, and what
        // the global search already read is not withheld.
        let found = dirs
            .project
            .iter()
            .flat_map(|dir| files(dir, &mut Vec::new()))
            .filter_map(|path| fs::canonicalize(path).ok())
            .filter(|canonical| !seen.contains(canonical))
            .collect::<HashSet<_>>()
            .len();
        catalog.withheld = (found > 0).then(|| Withheld {
            root: root.clone(),
            found,
        });
    }
    catalog
}

/// The Markdown files of a searched directory by name. A directory that is not there
/// is ordinary, since most are not; one that is there and cannot be read is reported.
pub(crate) fn files(dir: &Path, skipped: &mut Vec<Skipped>) -> Vec<PathBuf> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                skipped.push(Skipped {
                    path: dir.to_path_buf(),
                    problem: format!("the directory could not be read: {error}"),
                });
            }
            return Vec::new();
        }
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "md") && !path.is_dir())
        .collect();
    paths.sort();
    paths
}

/// The text of the file at `path` and where it really is, which has to be below
/// `within` when that is given.
pub(crate) fn open(path: &Path, within: Option<&Path>) -> Result<(PathBuf, String), String> {
    let unread = |error: std::io::Error| format!("it could not be read: {error}");
    let canonical = fs::canonicalize(path).map_err(unread)?;
    if within.is_some_and(|root| !canonical.starts_with(root)) {
        return Err(format!(
            "it leads out of the project, to {}",
            canonical.display()
        ));
    }
    // A pipe or a device would hold up the start of every session.
    if !canonical.is_file() {
        return Err("it is not a file".to_owned());
    }
    let mut bytes = Vec::new();
    fs::File::open(&canonical)
        .and_then(|file| file.take(FILE_MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(unread)?;
    if bytes.len() as u64 > FILE_MAX_BYTES {
        return Err("it is larger than 1 MiB".to_owned());
    }
    let text = String::from_utf8(bytes).map_err(|_| "it is not valid UTF-8".to_owned())?;
    Ok((canonical, text))
}

#[cfg(test)]
mod tests;
