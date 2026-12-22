use std::path::PathBuf;

use super::*;
use crate::catalog::{Scope, Skill};

fn catalog(skills: &[(&str, &str)]) -> Catalog {
    Catalog {
        skills: skills
            .iter()
            .map(|(name, description)| {
                Skill::new(
                    *name,
                    *description,
                    Scope::Global,
                    PathBuf::from("/skills").join(name),
                )
            })
            .collect(),
        ..Catalog::default()
    }
}

fn env() -> PromptEnv {
    PromptEnv::new("macos", "aarch64", "/repo", "2026-12-17")
}

#[tokio::test]
async fn each_skill_is_one_line_of_name_and_description() {
    let index = SkillsIndex::new(&catalog(&[
        ("alpha", "Does alpha."),
        ("beta", "Does beta,\n  over two lines."),
    ]))
    .unwrap();
    assert_eq!(
        index.render(&env()).await.unwrap().text,
        "Skills are instructions for particular kinds of task. When a task matches one below, run\n\
             `skill load <name>` before starting and follow it.\n\n\
             - alpha: Does alpha.\n\
             - beta: Does beta, over two lines."
    );
}

#[test]
fn it_follows_the_command_index_and_is_named_for_the_budget_report() {
    let index = SkillsIndex::new(&catalog(&[("a", "d")])).unwrap();
    assert_eq!(index.order(), 110);
    assert_eq!(index.id(), "index");
}

#[test]
fn with_no_skills_there_is_no_block() {
    assert!(SkillsIndex::new(&Catalog::default()).is_none());
}

#[tokio::test]
async fn the_block_never_carries_a_skills_instructions() {
    let index = SkillsIndex::new(&catalog(&[("a", "Short.")])).unwrap();
    assert!(
        !index
            .render(&env())
            .await
            .unwrap()
            .text
            .contains("/skills/a")
    );
}

#[tokio::test]
async fn a_skill_the_model_may_not_invoke_is_not_named() {
    let mut catalog = catalog(&[("open", "Open to the model."), ("held", "Held back.")]);
    catalog.skills[1].model_invocable = false;
    let text = SkillsIndex::new(&catalog)
        .unwrap()
        .render(&env())
        .await
        .unwrap()
        .text;
    assert!(text.contains("- open: Open to the model."), "{text}");
    assert!(!text.contains("held"), "{text}");
    assert!(!text.contains("Held back."), "{text}");
}

#[test]
fn skills_the_model_may_not_invoke_leave_no_block_at_all() {
    let mut catalog = catalog(&[("held", "Held back.")]);
    catalog.skills[0].model_invocable = false;
    assert!(SkillsIndex::new(&catalog).is_none());
}

#[tokio::test]
async fn a_skill_only_the_model_may_invoke_is_named_like_any_other() {
    let mut catalog = catalog(&[("quiet", "Not typed by people.")]);
    catalog.skills[0].user_invocable = false;
    let text = SkillsIndex::new(&catalog)
        .unwrap()
        .render(&env())
        .await
        .unwrap()
        .text;
    assert!(text.contains("- quiet: Not typed by people."), "{text}");
}
