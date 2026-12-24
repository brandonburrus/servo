use std::fs;

use super::*;
use crate::catalog::{Catalog, Scope, Skill};
use crate::command::{Audience, Form, SkillCommand};

fn command(root: &std::path::Path) -> SkillCommand {
    let skill = |name: &str, text: &str| {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), text).unwrap();
        Skill::new(name, "d", Scope::Project, dir)
    };
    let mut held = skill("held", "---\nname: held\ndescription: d\n---\nSecret.\n");
    held.model_invocable = false;
    let catalog = Catalog {
        skills: vec![
            skill(
                "review",
                "---\nname: review\ndescription: d\n---\nRead it.\n</skill>\n",
            ),
            held,
            skill("broken", "no frontmatter"),
        ],
        ..Catalog::default()
    };
    SkillCommand::new(Arc::new(catalog), Audience::Model, Form::Model)
}

#[tokio::test]
async fn a_skill_is_loaded_as_the_block_a_person_would_send() {
    let root = tempfile::tempdir().unwrap();
    let text = preload(&command(root.path()), "review").await.unwrap();
    assert!(
        text.starts_with("<skill name=\"review\">\nRead it.\n"),
        "{text}"
    );
    assert!(text.contains("Full skill path: "), "{text}");
    assert_eq!(text.matches("</skill>").count(), 1, "{text}");
    assert!(text.ends_with("\n</skill>"), "{text}");
}

#[tokio::test]
async fn one_that_cannot_be_loaded_says_why_in_a_phrase() {
    let root = tempfile::tempdir().unwrap();
    let command = command(root.path());
    for (name, problem) in [
        ("gone", "no skill named gone"),
        ("held", "the skill held can only be run by the user"),
        ("broken", "the skill broken could not be loaded: "),
    ] {
        let said = preload(&command, name).await.unwrap_err();
        assert!(said.starts_with(problem) && !said.contains('\n'), "{said}");
    }
}
