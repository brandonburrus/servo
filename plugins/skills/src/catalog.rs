//! Finding skills on disk: which directories are searched, which skill wins a
//! name, and what is left out and why.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_plugin_sdk::packages::Package;

use crate::files::{self, CommandFiles};
use crate::settings::Dirs;
use crate::skill;

/// The file that makes a directory a skill.
pub(crate) const SKILL_FILE: &str = "SKILL.md";

/// The most a skill file may weigh. The specification asks for under 500 lines; this
/// only stops a file that is not a skill, or is hostile, from being read whole.
pub(crate) const FILE_MAX_BYTES: u64 = 1024 * 1024;

/// Where a skill came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    /// Found in the project's own directories.
    Project,
    /// Found in the user's own directories.
    Global,
    /// Brought by an Agent Plugin.
    Package,
}

impl Scope {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Global => "global",
            Self::Package => "plugin",
        }
    }
}

/// A skill that was found and is valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Skill {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) scope: Scope,
    /// The skill's directory, as it was reached from a searched directory.
    pub(crate) dir: PathBuf,
    /// What a person is shown after `/<name>`, from `argument-hint`.
    pub(crate) argument_hint: Option<String>,
    /// Whether the model may load it: false when `disable-model-invocation` is true.
    pub(crate) model_invocable: bool,
    /// Whether a person may run it as `/<name>`: false when `user-invocable` is false.
    pub(crate) user_invocable: bool,
    /// The Agent Plugin it is part of, whose folders its text may name.
    pub(crate) package: Option<Arc<Package>>,
}

impl Skill {
    /// A skill both the model and a person may invoke, with no argument hint.
    pub(crate) fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        scope: Scope,
        dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            scope,
            dir: dir.into(),
            argument_hint: None,
            model_invocable: true,
            user_invocable: true,
            package: None,
        }
    }

    /// Read its file again.
    pub(crate) fn read(&self) -> Result<skill::Parsed, String> {
        let text = read_skill_file(&self.dir)?;
        let Some(package) = &self.package else {
            let dir_name = self.dir.file_name().unwrap_or_default();
            return skill::parse(&text, &dir_name.to_string_lossy());
        };
        let mut parsed = skill::parse_packaged(&self.name, &text)?;
        parsed.body = package.fill_in(&parsed.body, Some(&self.dir));
        Ok(parsed)
    }

    pub(crate) fn file(&self) -> PathBuf {
        self.dir.join(SKILL_FILE)
    }
}

/// A skill passed over because an earlier one has its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shadowed {
    pub(crate) name: String,
    pub(crate) scope: Scope,
    pub(crate) dir: PathBuf,
    /// The directory of the skill that has the name.
    pub(crate) by: PathBuf,
    /// Whether the skill passed over may be loaded by the model, which decides
    /// whether the model may be told it exists.
    pub(crate) model_invocable: bool,
}

/// A directory that holds a `SKILL.md` that could not be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Skipped {
    pub(crate) dir: PathBuf,
    pub(crate) problem: String,
}

/// Project skills that exist but were not read, because the project is not trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Withheld {
    pub(crate) root: PathBuf,
    pub(crate) found: usize,
}

/// Every skill a session can load, and what was left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Catalog {
    /// Sorted by name.
    pub(crate) skills: Vec<Skill>,
    pub(crate) shadowed: Vec<Shadowed>,
    pub(crate) skipped: Vec<Skipped>,
    pub(crate) withheld: Option<Withheld>,
    /// The directories that were searched, in precedence order.
    pub(crate) searched: Vec<PathBuf>,
    pub(crate) project_trusted: bool,
    /// The commands that are files, which only a person is told of.
    pub(crate) commands: CommandFiles,
}

impl Catalog {
    pub(crate) fn find(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|skill| skill.name == name)
    }
}

/// Search the directories, project first and then global, each in the order given.
///
/// A skill's name belongs to the first one found with it. The same directory
/// reached twice, through a symlink or two listed paths, is one skill and not a
/// conflict. Project directories are only read when the project is trusted: they
/// are the repository's own text, and a skill is instructions the model follows.
pub(crate) fn discover(dirs: &Dirs) -> Catalog {
    let mut catalog = Catalog {
        project_trusted: dirs.project_trusted,
        ..Catalog::default()
    };
    let mut seen_dirs = HashSet::new();
    let mut by_name: BTreeMap<String, Skill> = BTreeMap::new();

    let project: &[PathBuf] = if dirs.project_trusted {
        &dirs.project
    } else {
        &[]
    };
    let searches = project
        .iter()
        .map(|dir| (Scope::Project, dir))
        .chain(dirs.global.iter().map(|dir| (Scope::Global, dir)));
    for (scope, root) in searches {
        catalog.searched.push(root.clone());
        for entry in children(root, &mut catalog.skipped) {
            let Some(found) = candidate(&entry) else {
                continue;
            };
            let Ok(canonical) = fs::canonicalize(&found) else {
                continue;
            };
            if !seen_dirs.insert(canonical.clone()) {
                continue;
            }
            match read_metadata(&found, &canonical) {
                Err(problem) => catalog.skipped.push(Skipped {
                    dir: found,
                    problem,
                }),
                Ok(parsed) => match by_name.get(&parsed.name) {
                    Some(winner) => catalog.shadowed.push(Shadowed {
                        name: parsed.name,
                        scope,
                        dir: found,
                        by: winner.dir.clone(),
                        model_invocable: parsed.model_invocable,
                    }),
                    None => {
                        by_name.insert(
                            parsed.name.clone(),
                            Skill {
                                argument_hint: parsed.argument_hint,
                                model_invocable: parsed.model_invocable,
                                user_invocable: parsed.user_invocable,
                                ..Skill::new(parsed.name, parsed.description, scope, found)
                            },
                        );
                    }
                },
            }
        }
    }
    for package in &dirs.packages {
        for part in &package.skills {
            let mut found = Skill::new(&part.name, "", Scope::Package, &part.dir);
            found.package = Some(Arc::clone(package));
            match found.read() {
                Err(problem) => catalog.skipped.push(Skipped {
                    dir: found.dir,
                    problem,
                }),
                Ok(parsed) => {
                    found.description = parsed.description;
                    found.argument_hint = parsed.argument_hint;
                    found.model_invocable = parsed.model_invocable;
                    found.user_invocable = parsed.user_invocable;
                    // Its name starts with that of its package, so no other skill has it.
                    by_name.insert(part.name.clone(), found);
                }
            }
        }
    }
    catalog.skills = by_name.into_values().collect();

    if !dirs.project_trusted
        && let Some(root) = &dirs.project_root
    {
        // Counted by the directory a skill really is, and not the ones the global
        // search already loaded: with the project root at the user's home the two
        // lists overlap, and skills that loaded are not withheld.
        let found = dirs
            .project
            .iter()
            .flat_map(|dir| children(dir, &mut Vec::new()))
            .filter_map(|entry| candidate(&entry))
            .filter_map(|found| fs::canonicalize(found).ok())
            .filter(|canonical| !seen_dirs.contains(canonical))
            .collect::<HashSet<_>>()
            .len();
        if found > 0 {
            catalog.withheld = Some(Withheld {
                root: root.clone(),
                found,
            });
        }
    }
    catalog.commands = files::discover(dirs, &catalog);
    catalog
}

/// The entries of a searched directory by name. A directory that is not there is
/// ordinary, since most are not; one that is there and cannot be read is reported.
fn children(root: &Path, skipped: &mut Vec<Skipped>) -> Vec<PathBuf> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            skipped.push(Skipped {
                dir: root.to_path_buf(),
                problem: format!("the directory could not be read: {error}"),
            });
            return Vec::new();
        }
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(std::result::Result::ok)
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
}

/// The path, when it is a directory (or a link to one) holding a `SKILL.md`.
///
/// A directory with no such file is just a directory, so it says nothing.
fn candidate(path: &Path) -> Option<PathBuf> {
    let is_dir = fs::metadata(path).is_ok_and(|meta| meta.is_dir());
    let has_file = fs::metadata(path.join(SKILL_FILE)).is_ok_and(|meta| meta.is_file());
    (is_dir && has_file).then(|| path.to_path_buf())
}

/// Read a skill file, checking that it is the skill's own and not a link out.
///
/// `skill <name>` reads this file from the host, outside the sandbox the model's own
/// commands run in, so a `SKILL.md` that links to some other file must not be able
/// to put that file in the transcript.
pub(crate) fn read_skill_file(dir: &Path) -> Result<String, String> {
    let file = dir.join(SKILL_FILE);
    read_text(&file, Some((dir, "skill directory"))).map_err(|problem| {
        match problem.strip_prefix("it ") {
            Some(rest) => format!("{SKILL_FILE} {rest}"),
            None => problem,
        }
    })
}

/// The text of `file`, which has to be in the folder `within`, called that, once links are followed.
///
/// The problem starts with "it", which is the file.
pub(crate) fn read_text(file: &Path, within: Option<(&Path, &str)>) -> Result<String, String> {
    let unreadable = |error: std::io::Error| format!("it could not be read: {error}");
    let real = fs::canonicalize(file).map_err(unreadable)?;
    if let Some((within, called)) = within {
        let within = fs::canonicalize(within).map_err(unreadable)?;
        if !real.starts_with(within) {
            return Err(format!(
                "it resolves outside its {called}, to {}",
                real.display()
            ));
        }
    }
    let mut bytes = Vec::new();
    fs::File::open(&real)
        .and_then(|file| file.take(FILE_MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(unreadable)?;
    if bytes.len() as u64 > FILE_MAX_BYTES {
        return Err("it is larger than 1 MiB".to_owned());
    }
    String::from_utf8(bytes).map_err(|_| "it is not valid UTF-8".to_owned())
}

fn read_metadata(dir: &Path, canonical_dir: &Path) -> Result<skill::Parsed, String> {
    let text = read_skill_file(dir)?;
    // The name has to match the directory the skill is reached by, which for a
    // symlinked skill directory is the link's name and not the target's.
    let dir_name = dir
        .file_name()
        .or_else(|| canonical_dir.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    skill::parse(&text, &dir_name)
}

#[cfg(test)]
mod tests;
