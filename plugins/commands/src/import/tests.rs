use std::sync::Arc;

use servo_agent_plugin_sdk::ImportReport;

use super::*;
use crate::testing::{Fake, Said};

fn report() -> ImportReport {
    let config = ("~/.servo/config.json".to_owned(), "1 MCP server".to_owned());
    ImportReport::new(1, vec![config])
}

async fn ran(said: &Said, args: &str) -> Result<()> {
    Import.run(args, said, Arc::new(Fake::default())).await
}

#[tokio::test]
async fn it_brings_from_every_tool_or_from_the_one_that_is_named() {
    for (args, asked) in [("", "all"), ("  Codex ", "codex")] {
        let mut said = Said::new();
        said.imported = Some(Some(report()));
        ran(&said, args).await.unwrap();
        assert_eq!(said.imports(), [asked]);
        assert_eq!(said.noted(), [report().text()]);
        assert!(said.heard_done());
    }
}

#[tokio::test]
async fn one_that_was_left_says_nothing_and_did_nothing() {
    let mut said = Said::new();
    said.imported = Some(None);
    ran(&said, "").await.unwrap();
    assert!(said.noted().is_empty());
    assert!(!said.heard_done());
}

#[tokio::test]
async fn a_tool_it_does_not_know_is_refused_with_those_it_does() {
    let error = ran(&Said::new(), "vim").await.unwrap_err().to_string();
    assert!(error.contains("does not know 'vim'"), "{error}");
    assert!(
        error.contains("claude, codex, cursor, copilot, opencode, pi"),
        "{error}"
    );
}

#[tokio::test]
async fn completion_has_the_tools_by_what_is_typed() {
    let offered = async |typed: &str| -> Vec<String> {
        let said = Said::new();
        let all = Import.completions(typed, &said, Fake::ready()).await;
        all.into_iter().map(|one| one.value).collect()
    };
    assert_eq!(offered("").await.len(), 6);
    assert_eq!(offered("co").await, ["codex", "copilot"]);
}
