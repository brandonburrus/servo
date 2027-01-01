//! What another plugin may know of the skills here: see [`SkillSources`].

use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{KnownSkill, SKILL_PARENTS, SkillDraft, SkillSources};

use crate::catalog::{Skill, discover, read_skill_file};
use crate::settings::{Dirs, SKILLS_DIR};
use crate::skill::{parse_draft, written};

pub(crate) struct Sources(pub(crate) Dirs);

impl Sources {
    /// The project's folders of skills that Servo writes to. The host refuses any other.
    fn folders(&self) -> impl Iterator<Item = &PathBuf> {
        let root = self.0.project_root.as_deref().unwrap_or(Path::new(""));
        self.0.project.iter().filter(move |dir| {
            let mut parents = SKILL_PARENTS.iter();
            parents.any(|parent| **dir == root.join(parent).join(SKILLS_DIR))
        })
    }

    /// Whether `skill` is a folder of the project itself, and no link leads there.
    fn is_own(&self, skill: &Skill) -> bool {
        let mut folders = self.folders();
        folders.any(|dir| Some(dir.as_path()) == skill.dir.parent())
            && !skill.dir.is_symlink()
            && !skill.file().is_symlink()
    }
}

impl SkillSources for Sources {
    fn find(&self) -> Vec<KnownSkill> {
        let known = discover(&self.0).skills.into_iter().map(|skill| {
            let text = self
                .is_own(&skill)
                .then(|| read_skill_file(&skill.dir).ok());
            let file = text.flatten().map(|text| (skill.file(), text));
            KnownSkill::new(skill.name, skill.description).with_file(file)
        });
        known.collect()
    }

    fn folder(&self) -> Option<PathBuf> {
        if !self.0.project_trusted {
            return None;
        }
        let first = self.folders().next();
        let there = self.folders().find(|dir| dir.is_dir());
        there.or(first).cloned()
    }

    fn write(&self, old: Option<&str>, draft: &SkillDraft) -> Result<String, String> {
        written(old, &draft.name, &draft.description, &draft.instructions)
    }

    fn check(&self, text: &str) -> Result<SkillDraft, String> {
        let (is, others) = parse_draft(text)?;
        Ok(SkillDraft::new(is.name, is.description)
            .with_instructions(is.body.trim().to_owned())
            .with_others(others))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const ONE: &str = "---\nname: one\ndescription: Does one thing\n---\nDo it.\n";

    fn sources(root: &Path, trusted: bool) -> Sources {
        let mut dirs = Dirs::only(root.join("home"));
        dirs.project = ["mine/skills", ".servo/skills", ".claude/skills"]
            .map(|dir| root.join(dir))
            .to_vec();
        dirs.project_root = Some(root.to_path_buf());
        dirs.project_trusted = trusted;
        Sources(dirs)
    }

    fn put(root: &Path, folder: &str, text: &str) {
        let folder = root.join(folder);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("SKILL.md"), text).unwrap();
    }

    #[test]
    fn a_new_one_goes_into_the_first_folder_that_is_there() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let known = sources(root, true);
        assert_eq!(known.folder(), Some(root.join(".servo/skills")));
        put(root, "mine/skills/three", &ONE.replace("one", "three"));
        put(root, ".claude/skills/one", ONE);
        put(root, "home/two", &ONE.replace("one", "two"));
        assert_eq!(known.folder(), Some(root.join(".claude/skills")));
        assert_eq!(sources(root, false).folder(), None);

        let all = known.find();
        let file = |name: &str| {
            let one = all.iter().find(|skill| skill.name == name);
            one.expect("it is there").file.clone()
        };
        let text = (root.join(".claude/skills/one/SKILL.md"), ONE.to_owned());
        assert_eq!(file("one"), Some(text));
        assert_eq!((file("two"), file("three")), (None, None));
    }

    #[test]
    fn a_change_leaves_the_other_fields() {
        let home = tempfile::tempdir().unwrap();
        let sources = sources(home.path(), true);
        let draft = SkillDraft::new("add-field", "Add a field: use it for the wire's types")
            .with_instructions("1. Run `task schema`.".to_owned());
        let new = sources.write(None, &draft).unwrap();
        assert_eq!(sources.check(&new), Ok(draft.clone()));

        let old = "---\nname: add-field\n# why\nuser-invocable: false\ndescription: >\n  Add\n---\nOld.\n";
        let changed = sources.write(Some(old), &draft).unwrap();
        assert!(
            changed.contains("# why\nuser-invocable: false\n"),
            "{changed}"
        );
        let others = vec!["user-invocable".to_owned()];
        assert_eq!(sources.check(&changed), Ok(draft.with_others(others)));
        for (old, name) in [(Some("no front matter"), "a"), (None, "Not a name")] {
            assert!(sources.write(old, &SkillDraft::new(name, "b")).is_err());
        }
        assert!(sources.check("---\nname: a\n---\n").is_err());
    }
}
