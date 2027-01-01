use servo_agent_plugin_sdk::ProgramPlace;

use super::*;
use crate::definition::Definition;
use crate::testing::{definition, with_programs};

fn index(definitions: Vec<Definition>) -> Option<DefinitionIndex> {
    DefinitionIndex::new(&crate::testing::agents(serde_json::json!({}), definitions))
}

fn env() -> PromptEnv {
    PromptEnv::new("macos", "aarch64", "/repo")
}

#[tokio::test]
async fn each_definition_is_one_line_of_name_and_description() {
    let mut wrapped = definition("beta");
    wrapped.description = "Does beta,\n  over two lines.".to_owned();
    let index = index(vec![definition("alpha"), wrapped]).unwrap();
    assert_eq!(
        index.render(&env()).await.unwrap().text,
        "`agent start` takes `--agent <name>` with one of these definitions:\n\n\
         - alpha: The alpha.\n\
         - beta: Does beta, over two lines."
    );
}

#[test]
fn it_follows_the_command_index() {
    let index = index(vec![definition("a")]).unwrap();
    assert_eq!(index.order(), 120);
    assert_eq!(index.id(), "definitions");
}

#[tokio::test]
async fn a_session_without_the_command_is_not_told_what_it_could_start() {
    let index = index(vec![definition("a")]).unwrap();
    let with = |commands: &[&str]| {
        env().with_commands(commands.iter().map(|name| (*name).to_owned()).collect())
    };
    assert!(index.render(&with(&["skill"])).await.is_none());
    assert!(index.render(&with(&["skill", "agent"])).await.is_some());
}

#[test]
fn with_no_definitions_there_is_no_block() {
    assert!(index(Vec::new()).is_none());
}

#[test]
fn a_description_is_cut_after_sixty_words() {
    let words = |count: usize| vec!["word"; count].join(" ");
    assert_eq!(brief(&words(60), DESCRIPTION_WORDS), words(60));
    assert_eq!(
        brief(&words(61), DESCRIPTION_WORDS),
        format!("{}...", words(60))
    );
    assert_eq!(brief("one", DESCRIPTION_WORDS), "one");
}

/// The user names a program, or the model does not hear of it, also where one worked before.
#[tokio::test]
async fn a_program_is_never_listed() {
    for allowed in [
        None,
        Some(ProgramPlace::Folder),
        Some(ProgramPlace::Worktree),
    ] {
        let index = DefinitionIndex::new(&with_programs(allowed)).unwrap();
        let text = index.render(&env()).await.unwrap().text;
        assert!(text.ends_with(":\n\n- reviewer: The reviewer."), "{text}");
    }
}
