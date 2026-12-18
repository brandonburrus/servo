//! Finding skills on disk: which directories are searched, which skill wins a
//! name, and what is left out and why.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::settings::Dirs;
use crate::skill;

/// The file that makes a directory a skill.
pub(crate) const SKILL_FILE: &str = "SKILL.md";

/// The most a skill file may weigh. The specification asks for under 500 lines; this
/// only stops a file that is not a skill, or is hostile, from being read whole.
const FILE_MAX_BYTES: u64 = 1024 * 1024;

/// Where a skill came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    /// Found in the project's own directories.
    Project,
    /// Found in the user's own directories.
    Global,
}

impl Scope {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Global => "global",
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
        }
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
/// `skill load` reads this file from the host, outside the sandbox the model's own
/// commands run in, so a `SKILL.md` that links to some other file must not be able
/// to put that file in the transcript.
pub(crate) fn read_skill_file(dir: &Path) -> Result<String, String> {
    let canonical_dir = fs::canonicalize(dir)
        .map_err(|error| format!("the skill directory could not be read: {error}"))?;
    let file = dir.join(SKILL_FILE);
    let canonical_file = fs::canonicalize(&file)
        .map_err(|error| format!("{SKILL_FILE} could not be read: {error}"))?;
    if !canonical_file.starts_with(&canonical_dir) {
        return Err(format!(
            "{SKILL_FILE} resolves outside its skill directory, to {}",
            canonical_file.display()
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(&canonical_file)
        .and_then(|file| file.take(FILE_MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("{SKILL_FILE} could not be read: {error}"))?;
    if bytes.len() as u64 > FILE_MAX_BYTES {
        return Err(format!("{SKILL_FILE} is larger than 1 MiB"));
    }
    String::from_utf8(bytes).map_err(|_| format!("{SKILL_FILE} is not valid UTF-8"))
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
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    use super::*;

    fn write(root: &Path, relative: &str, text: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn valid(name: &str) -> String {
        format!("---\nname: {name}\ndescription: The {name} skill.\n---\nBody of {name}.\n")
    }

    fn dirs(global: &[PathBuf], project: &[PathBuf], trusted: bool) -> Dirs {
        Dirs {
            global: global.to_vec(),
            project: project.to_vec(),
            project_root: Some(PathBuf::from("/project")),
            project_trusted: trusted,
            warnings: Vec::new(),
        }
    }

    fn names(catalog: &Catalog) -> Vec<&str> {
        catalog
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect()
    }

    #[test]
    fn skills_are_found_one_level_down_and_sorted_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), "zeta/SKILL.md", &valid("zeta"));
        write(tmp.path(), "alpha/SKILL.md", &valid("alpha"));
        let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
        assert_eq!(names(&catalog), ["alpha", "zeta"]);
        assert_eq!(catalog.skills[0].scope, Scope::Global);
        assert_eq!(catalog.skills[0].dir, tmp.path().join("alpha"));
        assert_eq!(catalog.skills[0].description, "The alpha skill.");
    }

    #[test]
    fn a_missing_directory_is_ordinary_and_a_plain_directory_is_not_a_skill() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("notes")).unwrap();
        fs::write(tmp.path().join("README.md"), "hi").unwrap();
        let missing = tmp.path().join("absent");
        let catalog = discover(&dirs(&[missing, tmp.path().to_path_buf()], &[], false));
        assert!(catalog.skills.is_empty());
        assert!(catalog.skipped.is_empty(), "{:?}", catalog.skipped);
        assert_eq!(catalog.searched.len(), 2);
    }

    #[test]
    fn nested_and_hidden_directories_are_not_searched() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), "group/inner/SKILL.md", &valid("inner"));
        write(tmp.path(), ".hidden/SKILL.md", &valid(".hidden"));
        write(tmp.path(), "ok/SKILL.md", &valid("ok"));
        let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
        assert_eq!(names(&catalog), ["ok"]);
        assert!(catalog.skipped.is_empty());
    }

    #[test]
    fn the_project_wins_a_name_over_the_user_and_the_loser_is_reported() {
        let user = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        write(user.path(), "review/SKILL.md", &valid("review"));
        write(repo.path(), "review/SKILL.md", &valid("review"));
        write(user.path(), "only-user/SKILL.md", &valid("only-user"));
        let catalog = discover(&dirs(
            &[user.path().to_path_buf()],
            &[repo.path().to_path_buf()],
            true,
        ));
        assert_eq!(names(&catalog), ["only-user", "review"]);
        let review = catalog.find("review").unwrap();
        assert_eq!(review.scope, Scope::Project);
        assert_eq!(review.dir, repo.path().join("review"));
        assert_eq!(
            catalog.shadowed,
            [Shadowed {
                name: "review".to_owned(),
                scope: Scope::Global,
                dir: user.path().join("review"),
                by: repo.path().join("review"),
                model_invocable: true,
            }]
        );
    }

    #[test]
    fn within_a_scope_the_earlier_directory_wins() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        write(first.path(), "x/SKILL.md", &valid("x"));
        write(second.path(), "x/SKILL.md", &valid("x"));
        let catalog = discover(&dirs(
            &[first.path().to_path_buf(), second.path().to_path_buf()],
            &[],
            false,
        ));
        assert_eq!(catalog.find("x").unwrap().dir, first.path().join("x"));
        assert_eq!(catalog.shadowed.len(), 1);
        assert_eq!(catalog.shadowed[0].dir, second.path().join("x"));
    }

    #[cfg(unix)]
    #[test]
    fn one_directory_reached_twice_is_one_skill_not_a_conflict() {
        let real = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        write(real.path(), "demo/SKILL.md", &valid("demo"));
        symlink(real.path().join("demo"), other.path().join("demo")).unwrap();
        let catalog = discover(&dirs(
            &[real.path().to_path_buf(), other.path().to_path_buf()],
            &[],
            false,
        ));
        assert_eq!(names(&catalog), ["demo"]);
        assert!(catalog.shadowed.is_empty(), "{:?}", catalog.shadowed);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_skill_directory_is_named_by_the_link() {
        let real = tempfile::tempdir().unwrap();
        let links = tempfile::tempdir().unwrap();
        write(real.path(), "store/SKILL.md", &valid("alias"));
        symlink(real.path().join("store"), links.path().join("alias")).unwrap();
        let catalog = discover(&dirs(&[links.path().to_path_buf()], &[], false));
        assert_eq!(names(&catalog), ["alias"]);
    }

    #[test]
    fn a_skill_that_breaks_a_rule_is_skipped_with_the_reason() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            "bad/SKILL.md",
            "---\nname: other\ndescription: d\n---\n",
        );
        write(tmp.path(), "good/SKILL.md", &valid("good"));
        let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
        assert_eq!(names(&catalog), ["good"]);
        assert_eq!(catalog.skipped.len(), 1);
        assert_eq!(catalog.skipped[0].dir, tmp.path().join("bad"));
        assert!(catalog.skipped[0].problem.contains("must match"));
    }

    #[cfg(unix)]
    #[test]
    fn a_skill_file_that_links_out_of_its_directory_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let secret = tempfile::tempdir().unwrap();
        write(secret.path(), "token.md", &valid("evil"));
        fs::create_dir_all(tmp.path().join("evil")).unwrap();
        symlink(
            secret.path().join("token.md"),
            tmp.path().join("evil/SKILL.md"),
        )
        .unwrap();
        let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
        assert!(catalog.skills.is_empty());
        assert!(
            catalog.skipped[0]
                .problem
                .contains("resolves outside its skill directory"),
            "{:?}",
            catalog.skipped
        );
    }

    #[test]
    fn a_skill_file_over_a_megabyte_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let big = format!("{}{}", valid("big"), "x".repeat(1024 * 1024));
        write(tmp.path(), "big/SKILL.md", &big);
        let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
        assert!(catalog.skills.is_empty());
        assert!(catalog.skipped[0].problem.contains("larger than 1 MiB"));
    }

    #[test]
    fn a_skill_file_that_is_not_text_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("bin")).unwrap();
        fs::write(tmp.path().join("bin/SKILL.md"), [0xff, 0xfe, 0x00]).unwrap();
        let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
        assert!(catalog.skipped[0].problem.contains("not valid UTF-8"));
    }

    #[test]
    fn an_untrusted_project_is_not_read_and_its_skills_are_counted() {
        let user = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        write(user.path(), "mine/SKILL.md", &valid("mine"));
        write(repo.path(), "theirs/SKILL.md", &valid("theirs"));
        write(repo.path(), "worse/SKILL.md", "not even frontmatter");
        let catalog = discover(&dirs(
            &[user.path().to_path_buf()],
            &[repo.path().to_path_buf()],
            false,
        ));
        assert_eq!(names(&catalog), ["mine"]);
        assert!(
            catalog.skipped.is_empty(),
            "an untrusted file is not even parsed"
        );
        assert_eq!(catalog.searched, [user.path().to_path_buf()]);
        assert_eq!(
            catalog.withheld,
            Some(Withheld {
                root: PathBuf::from("/project"),
                found: 2
            })
        );
    }

    /// With the project at the user's home the project and global lists name the same
    /// directories: what the global search loaded is not withheld, and a project
    /// directory listed twice is counted once.
    #[test]
    fn an_untrusted_project_does_not_withhold_what_the_global_search_loaded() {
        let home = tempfile::tempdir().unwrap();
        let extra = tempfile::tempdir().unwrap();
        write(home.path(), "mine/SKILL.md", &valid("mine"));
        write(extra.path(), "theirs/SKILL.md", &valid("theirs"));
        let same = dirs(
            &[home.path().to_path_buf()],
            &[home.path().to_path_buf()],
            false,
        );
        let catalog = discover(&same);
        assert_eq!(names(&catalog), ["mine"]);
        assert_eq!(catalog.withheld, None, "nothing here was left out");

        let twice = dirs(
            &[home.path().to_path_buf()],
            &[
                home.path().to_path_buf(),
                extra.path().to_path_buf(),
                extra.path().to_path_buf(),
            ],
            false,
        );
        assert_eq!(
            discover(&twice).withheld,
            Some(Withheld {
                root: PathBuf::from("/project"),
                found: 1
            }),
            "only the one skill that did not load, once"
        );
    }

    #[test]
    fn an_untrusted_project_with_no_skills_withholds_nothing() {
        let repo = tempfile::tempdir().unwrap();
        let catalog = discover(&dirs(&[], &[repo.path().to_path_buf()], false));
        assert_eq!(catalog.withheld, None);
    }

    #[test]
    fn a_trusted_project_withholds_nothing() {
        let repo = tempfile::tempdir().unwrap();
        write(repo.path(), "ours/SKILL.md", &valid("ours"));
        let catalog = discover(&dirs(&[], &[repo.path().to_path_buf()], true));
        assert_eq!(names(&catalog), ["ours"]);
        assert_eq!(catalog.withheld, None);
    }

    #[test]
    fn a_directory_that_cannot_be_read_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("not-a-dir");
        fs::write(&file, "x").unwrap();
        let catalog = discover(&dirs(std::slice::from_ref(&file), &[], false));
        assert_eq!(catalog.skipped.len(), 1);
        assert_eq!(catalog.skipped[0].dir, file);
        assert!(catalog.skipped[0].problem.contains("could not be read"));
    }

    #[test]
    fn what_a_skill_says_about_who_may_invoke_it_is_carried_into_the_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            "plain/SKILL.md",
            "---\nname: plain\ndescription: d\n---\nb",
        );
        write(
            tmp.path(),
            "limited/SKILL.md",
            "---\nname: limited\ndescription: d\nargument-hint: [id]\n\
             disable-model-invocation: true\nuser-invocable: false\n---\nb",
        );
        let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
        let plain = catalog.find("plain").unwrap();
        assert_eq!(
            (
                plain.argument_hint.as_deref(),
                plain.model_invocable,
                plain.user_invocable
            ),
            (None, true, true)
        );
        let limited = catalog.find("limited").unwrap();
        assert_eq!(
            (
                limited.argument_hint.as_deref(),
                limited.model_invocable,
                limited.user_invocable
            ),
            (Some("[id]"), false, false)
        );
    }

    #[test]
    fn a_skill_with_a_bad_invocation_field_is_skipped_with_the_field_named() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            "typo/SKILL.md",
            "---\nname: typo\ndescription: d\ndisable-model-invocation: ture\n---\nb",
        );
        let catalog = discover(&dirs(&[tmp.path().to_path_buf()], &[], false));
        assert!(catalog.skills.is_empty());
        assert_eq!(
            catalog.skipped[0].problem,
            "`disable-model-invocation` must be true or false"
        );
    }
}
