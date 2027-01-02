//! Skills for an app, which lists them and changes them for the owner.

use std::fs;
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::protocol::rpc::{DefinedSkill, DefinedSkills, SkillStarts, WriteSkill};
use servo_agent_plugin_sdk::{ConfigScope, PluginConfig, Result, Warning, set_yaml_field};

use crate::catalog::{Scope, Skill, discover, read_skill_file};
use crate::settings::Dirs;
use crate::skill::{self, HINT_MAX};

/// The most files of a skill that are counted.
const FILES_MAX: u32 = 1000;

/// Every skill that a session with `config` finds in a folder. Those directly in one of
/// `editable` can be changed.
///
/// # Errors
///
/// Settings that cannot be read.
pub fn defined(config: &PluginConfig, editable: &[PathBuf]) -> Result<DefinedSkills> {
    let catalog = discover(&Dirs::resolve(config)?);
    let own = catalog.skills.iter().filter(|skill| is_in_folder(skill));
    let rows = own.map(|skill| row(skill, editable));
    let skipped = catalog.skipped.iter().map(|skipped| {
        Warning::new(
            format!(
                "{} was not read: {}",
                skipped.dir.display(),
                skipped.problem
            ),
            "fix its SKILL.md, or move the folder away",
        )
    });
    Ok(DefinedSkills::new(rows.collect(), skipped.collect()))
}

/// The skill whose file is at `path`, when [`defined`] lists it, with the whole text of its
/// file and its instructions.
///
/// # Errors
///
/// Settings that cannot be read.
pub fn defined_at(
    config: &PluginConfig,
    editable: &[PathBuf],
    path: &Path,
) -> Result<Option<(DefinedSkill, String, String)>> {
    let catalog = discover(&Dirs::resolve(config)?);
    let mut own = catalog.skills.iter().filter(|skill| is_in_folder(skill));
    let Some(found) = own.find(|skill| skill.file() == path) else {
        return Ok(None);
    };
    let text = read_skill_file(&found.dir).ok();
    Ok(text.and_then(|text| {
        let body = skill::parse(&text, &found.name).ok()?.body;
        Some((row(found, editable), text, body.trim().to_owned()))
    }))
}

fn is_in_folder(skill: &Skill) -> bool {
    skill.scope != Scope::Package
}

fn row(skill: &Skill, editable: &[PathBuf]) -> DefinedSkill {
    let scope = match skill.scope {
        Scope::Project => ConfigScope::Project,
        Scope::Global | Scope::Package => ConfigScope::User,
    };
    let is_known = editable
        .iter()
        .any(|dir| Some(dir.as_path()) == skill.dir.parent());
    let is_link = skill.dir.is_symlink() || skill.file().is_symlink();
    DefinedSkill::new(&skill.name, &skill.description, skill.file(), scope)
        .with_starts(SkillStarts::of(skill.user_invocable, skill.model_invocable))
        .with_argument_hint(skill.argument_hint.clone())
        .with_files(others_in(&skill.dir))
        .with_editable(is_known && !is_link)
}

/// How many files `dir` has besides its `SKILL.md`. No link is followed.
fn others_in(dir: &Path) -> u32 {
    let mut count = 0;
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            match entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                true => dirs.push(entry.path()),
                false => count += 1,
            }
            if count > FILES_MAX {
                return FILES_MAX;
            }
        }
    }
    count.saturating_sub(1)
}

/// The `SKILL.md` that says what `asked` does, made from `old`, whose other fields, comments,
/// and order stay.
///
/// # Errors
///
/// What a skill cannot say, or an `old` that is written in a way that does not let one field be
/// changed by itself. Each completes "the skill was not written: ...".
pub fn written(old: Option<&str>, asked: &WriteSkill) -> std::result::Result<String, String> {
    let hint = asked.argument_hint.as_deref().map(skill::one_line);
    let hint = hint.filter(|hint| !hint.is_empty());
    if hint
        .as_deref()
        .is_some_and(|hint| hint.chars().count() > HINT_MAX)
    {
        return Err(format!(
            "what to type after its name is longer than {HINT_MAX} characters"
        ));
    }
    let description = asked.description.trim();
    let text = skill::written(old, &asked.name, description, &asked.instructions)?;
    let (was, others) = skill::parse_draft(&text)?;
    let whole = skill::split(&text)?;
    let mut yaml = whole.yaml.to_owned();
    if was.argument_hint != hint {
        let hint = hint.as_deref().map(skill::scalar);
        set_yaml_field(&mut yaml, "argument-hint", hint.as_deref());
    }
    let (owner, model) = (asked.starts.by_owner(), asked.starts.by_model());
    if was.model_invocable != model {
        let value = (!model).then_some("true");
        set_yaml_field(&mut yaml, "disable-model-invocation", value);
    }
    if was.user_invocable != owner {
        let value = (!owner).then_some("false");
        set_yaml_field(&mut yaml, "user-invocable", value);
    }
    let text = format!("---\n{yaml}---\n{}", whole.body);
    // Read again, since a field may not be where it seems to be.
    let (is, now) = skill::parse_draft(&text)?;
    let is_ours = |key: &&String| {
        [
            "argument-hint",
            "disable-model-invocation",
            "user-invocable",
        ]
        .contains(&key.as_str())
    };
    let kept = others.iter().filter(|key| !is_ours(key));
    let holds = is.name == asked.name
        && is.description == description
        && is.body.trim() == asked.instructions.trim()
        && is.argument_hint == hint
        && (is.user_invocable, is.model_invocable) == (owner, model)
        && kept.eq(now.iter().filter(|key| !is_ours(key)));
    match holds {
        true => Ok(text),
        false => Err("its file is written in a way that only an editor can change".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> WriteSkill {
        WriteSkill::new("one", "Does: one thing", "1. Do it.")
    }

    #[test]
    fn a_new_one_says_only_what_was_asked() {
        let text = written(None, &asked()).unwrap();
        assert_eq!(
            text,
            "---\nname: one\ndescription: \"Does: one thing\"\n---\n\n1. Do it.\n"
        );
        let held = asked()
            .with_starts(SkillStarts::Owner)
            .with_argument_hint(Some("[version]".to_owned()));
        let text = written(Some(&text), &held).unwrap();
        assert!(
            text.contains("argument-hint: \"[version]\"\ndisable-model-invocation: true\n"),
            "{text}"
        );
        let back = written(Some(&text), &asked()).unwrap();
        assert!(!back.contains("argument-hint"), "{back}");
        assert!(!back.contains("invocation"), "{back}");
    }

    #[test]
    fn a_change_leaves_the_rest_of_the_file() {
        let old = "---\nname: one\n# why\nlicense: MIT\nuser-invocable: false\ndescription: Old\n---\nOld.\n";
        let text = written(Some(old), &asked().with_starts(SkillStarts::Nobody)).unwrap();
        assert!(
            text.starts_with("---\nname: one\n# why\nlicense: MIT\nuser-invocable: false\n"),
            "{text}"
        );
        assert!(text.contains("disable-model-invocation: true"), "{text}");
    }

    #[test]
    fn what_a_skill_cannot_say_is_refused() {
        let far = asked().with_argument_hint(Some("x".repeat(HINT_MAX + 1)));
        for asked in [
            far,
            WriteSkill::new("../out", "Away", ""),
            WriteSkill::new("one", " ", "No description"),
        ] {
            assert!(written(None, &asked).is_err(), "{asked:?}");
        }
        assert!(written(Some("no front matter"), &asked()).is_err());
    }

    #[test]
    fn the_other_files_are_counted_and_the_text_is_read() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().canonicalize().unwrap();
        let dir = root.join("skills/one");
        fs::create_dir_all(dir.join("scripts")).unwrap();
        let text = written(None, &asked()).unwrap();
        for (name, text) in [
            ("SKILL.md", text.as_str()),
            ("notes.md", ""),
            ("scripts/a.sh", ""),
            (".hidden", ""),
        ] {
            fs::write(dir.join(name), text).unwrap();
        }
        let skill = Skill::new("one", "Does: one thing", Scope::Global, &dir);
        let is = row(&skill, &[root.join("skills")]);
        assert_eq!(
            (is.files, is.editable, is.scope),
            (2, true, ConfigScope::User)
        );
        assert!(!row(&skill, &[]).editable);
    }
}
