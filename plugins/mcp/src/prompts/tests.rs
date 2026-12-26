use std::path::Path;

use super::*;
use crate::slash::tests::{Idle, Said};
use crate::testing::{Fake, resolved};
use rmcp::model::{PromptMessage, Resource, ResourceContents};
use servo_agent_sdk::SecretsHandle;

fn argument(name: &str, required: bool) -> ArgumentInfo {
    ArgumentInfo {
        name: name.to_owned(),
        description: String::new(),
        required,
    }
}

fn filled(arguments: &[ArgumentInfo], line: &str) -> Value {
    Value::Object(fill(arguments, line).expect("it fills"))
}

/// The commands of a server that has prompts, once it has listed them.
async fn commands() -> (PromptCommands, Arc<Server>) {
    let connections = Arc::new(Connections::new(
        resolved(&["github"]),
        &SecretsHandle::new(),
        Arc::new(Fake::offering()),
    ));
    let server = connections.get("github").expect("the server");
    let source = PromptCommands::new(connections);
    assert!(source.commands().is_empty(), "nothing is known of it yet");
    server
        .current_offers(Path::new("/work"))
        .await
        .expect("listed");
    (source, server)
}

async fn run(source: &PromptCommands, name: &str, args: &str, said: &Said) -> Result<()> {
    let commands = source.commands();
    let command = commands
        .iter()
        .find(|command| command.name() == name)
        .expect("the command");
    command.run(args, said, Arc::new(Idle)).await
}

#[tokio::test]
async fn each_prompt_is_a_command_of_its_server() {
    let (source, _) = commands().await;
    let commands = source.commands();
    let names: Vec<_> = commands.iter().map(|command| command.name()).collect();
    assert_eq!(names, ["github:review", "github:greet_me"]);
    assert_eq!(commands[0].usage(), "<number> [focus]");
    assert_eq!(
        commands[0].summary(),
        "Review a pull request against the guidelines."
    );
    assert_eq!(commands[0].kind(), Some("MCP prompt"));
    assert!(
        commands[0]
            .details()
            .contains("`number`: The pull request.")
    );
    assert!(commands[0].details().contains("`focus` (optional)"));
}

#[tokio::test]
async fn a_prompt_that_did_not_change_stays_the_same_command() {
    let (source, server) = commands().await;
    let before = source.commands();
    server
        .call(Path::new("/work"), "grow", Map::new())
        .await
        .expect("it grows");
    crate::testing::eventually("the new prompt is a command", || async {
        source.commands().len() == 3
    })
    .await;
    let after = source.commands();
    assert!(before.iter().zip(&after).all(|(a, b)| Arc::ptr_eq(a, b)));
}

#[tokio::test]
async fn a_prompt_sends_what_the_server_words() {
    let (source, _) = commands().await;
    let said = Said::new();
    run(&source, "github:review", "318 the \"new\" tests", &said)
        .await
        .expect("it runs");
    assert_eq!(
        *said.submitted.lock().expect("sent"),
        ["Review pull request 318. Look at the \"new\" tests most closely."]
    );
}

#[tokio::test]
async fn a_prompt_goes_by_the_servers_name_for_it() {
    let (source, _) = commands().await;
    let said = Said::new();
    run(&source, "github:greet_me", "", &said)
        .await
        .expect("it runs");
    assert_eq!(*said.submitted.lock().expect("sent"), ["Say hello to me."]);
}

#[tokio::test]
async fn what_is_missing_is_named_and_the_line_comes_back() {
    let (source, _) = commands().await;
    let mut said = Said::new();
    run(&source, "github:review", "", &said)
        .await
        .expect("the person goes on typing");
    assert!(said.submitted.lock().expect("nothing").is_empty());
    assert_eq!(said.printed(), "Warning: number is missing");
    let filled = said.filled.take().expect("a prompt");
    assert_eq!(filled.into_inner().expect("a line"), "/github:review ");

    // Where there is no prompt to put it in, the command fails.
    let refused = run(&source, "github:review", "", &said).await;
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("number is missing")
    );
}

#[test]
fn words_fill_the_arguments_in_order_and_the_last_takes_the_rest() {
    let two = [argument("a", true), argument("b", false)];
    assert_eq!(filled(&two, "one"), serde_json::json!({ "a": "one" }));
    assert_eq!(
        filled(&two, "one two  three"),
        serde_json::json!({ "a": "one", "b": "two  three" })
    );
    assert_eq!(
        filled(&two, r#""one two" "three four""#),
        serde_json::json!({ "a": "one two", "b": "three four" })
    );
    assert_eq!(
        filled(&two, "'' it's here"),
        serde_json::json!({ "a": "", "b": "it's here" })
    );
    assert_eq!(filled(&[], " "), serde_json::json!({}));
}

#[test]
fn a_line_that_does_not_fit_is_refused() {
    let two = [argument("a", true), argument("b", true)];
    assert_eq!(fill(&two, "one").unwrap_err(), "b is missing");
    assert!(fill(&two, "\"one").unwrap_err().contains("never closed"));
    assert!(fill(&[], "more").unwrap_err().contains("takes nothing"));
}

#[test]
fn a_prompt_can_hold_more_than_the_persons_text() {
    let said = |role, text: &str| PromptMessage::new_text(role, text);
    let one = GetPromptResult::new(vec![said(Role::User, "one"), said(Role::User, "two")]);
    assert_eq!(message("docs", "p", &one).expect("text"), "one\n\ntwo");

    let resource = ResourceContents::text("Round once.", "guide://money");
    let link = Resource::new("guide://more", "more");
    let both = GetPromptResult::new(vec![
        said(Role::User, "Read this:"),
        PromptMessage::new(Role::User, ContentBlock::resource(resource)),
        PromptMessage::new(Role::User, ContentBlock::ResourceLink(link)),
        PromptMessage::new(Role::Assistant, ContentBlock::image("AAAA", "image/png")),
    ]);
    assert_eq!(
        message("docs", "p", &both).expect("text"),
        "User:\nRead this:\n\n\
         User:\n<resource server=\"docs\" uri=\"guide://money\">\nRound once.\n</resource>\n\n\
         User:\n<resource server=\"docs\" uri=\"guide://more\" title=\"more\"/>\n\n\
         Assistant:\n[image/png, 3 bytes, not read]"
    );
}

#[test]
fn an_empty_prompt_and_one_that_is_too_long_are_refused() {
    let empty = message("docs", "p", &GetPromptResult::new(Vec::new()));
    assert!(empty.unwrap_err().to_string().contains("sent nothing"));
    let long = "x".repeat(LARGEST + 1);
    let long = GetPromptResult::new(vec![PromptMessage::new_text(Role::User, long)]);
    let refused = message("docs", "p", &long).unwrap_err().to_string();
    assert!(refused.contains("257 KiB"), "{refused}");
}
