//! The skills block of the system prompt: each skill by name and description, and
//! nothing of its instructions.

use servo_agent_sdk::{PromptContribution, PromptEnv};

use crate::catalog::Catalog;
use crate::skill::one_line;

/// After core's command index, which sits at 100: the index says `skill` exists
/// and this says what it can load.
const ORDER: i32 = 110;

const INTRODUCTION: &str = "\
Skills are instructions for particular kinds of task. When a task matches one below, run
`skill load <name>` before starting and follow it.";

/// The block, or nothing when there is no skill to name.
///
/// A skill that sets `disable-model-invocation` is left out: the model is told
/// about what it may load, and a description it must not act on is only noise.
#[derive(Debug)]
pub(crate) struct SkillsIndex {
    text: String,
}

impl SkillsIndex {
    pub(crate) fn new(catalog: &Catalog) -> Option<Self> {
        let lines: Vec<String> = catalog
            .skills
            .iter()
            .filter(|skill| skill.model_invocable)
            .map(|skill| format!("- {}: {}", skill.name, one_line(&skill.description)))
            .collect();
        if lines.is_empty() {
            return None;
        }
        Some(Self {
            text: format!("{INTRODUCTION}\n\n{}", lines.join("\n")),
        })
    }
}

impl PromptContribution for SkillsIndex {
    fn id(&self) -> &'static str {
        "index"
    }

    fn order(&self) -> i32 {
        ORDER
    }

    fn render(&self, _: &PromptEnv) -> Option<String> {
        Some(self.text.clone())
    }
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn each_skill_is_one_line_of_name_and_description() {
        let index = SkillsIndex::new(&catalog(&[
            ("alpha", "Does alpha."),
            ("beta", "Does beta,\n  over two lines."),
        ]))
        .unwrap();
        assert_eq!(
            index.render(&env()).unwrap(),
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

    #[test]
    fn the_block_never_carries_a_skills_instructions() {
        let index = SkillsIndex::new(&catalog(&[("a", "Short.")])).unwrap();
        assert!(!index.render(&env()).unwrap().contains("/skills/a"));
    }

    #[test]
    fn a_skill_the_model_may_not_invoke_is_not_named() {
        let mut catalog = catalog(&[("open", "Open to the model."), ("held", "Held back.")]);
        catalog.skills[1].model_invocable = false;
        let text = SkillsIndex::new(&catalog).unwrap().render(&env()).unwrap();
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

    #[test]
    fn a_skill_only_the_model_may_invoke_is_named_like_any_other() {
        let mut catalog = catalog(&[("quiet", "Not typed by people.")]);
        catalog.skills[0].user_invocable = false;
        let text = SkillsIndex::new(&catalog).unwrap().render(&env()).unwrap();
        assert!(text.contains("- quiet: Not typed by people."), "{text}");
    }
}
