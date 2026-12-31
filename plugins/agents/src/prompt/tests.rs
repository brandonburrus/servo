use super::*;
use crate::definition::Definition;
use crate::testing::definition;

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
    assert_eq!(brief(&words(60)), words(60));
    assert_eq!(brief(&words(61)), format!("{}...", words(60)));
    assert_eq!(brief("one"), "one");
}

/// The user names the others, or the model does not hear of them.
#[tokio::test]
async fn a_program_is_listed_only_where_the_user_let_it_work() {
    use crate::testing::with_programs;
    let text = async |allowed| {
        let index = DefinitionIndex::new(&with_programs(allowed)).unwrap();
        index.render(&env()).await.unwrap().text
    };
    let unasked = text(None).await;
    assert!(unasked.contains("- reviewer:"), "{unasked}");
    assert!(!unasked.contains("codex"), "{unasked}");
    let folder = text(Some(ProgramPlace::Folder)).await;
    assert!(
        folder.contains("- codex: Codex, another coding agent"),
        "{folder}"
    );
    assert!(!folder.contains("worktree"), "{folder}");
    let worktree = text(Some(ProgramPlace::Worktree)).await;
    assert!(worktree.contains("in a worktree of its own"), "{worktree}");
}
