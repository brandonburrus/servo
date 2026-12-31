use std::path::PathBuf;

use serde_json::json;
use servo_agent_sdk::ReasoningEffort;

use super::*;
use crate::testing::{agents, definition};

#[test]
fn an_agent_says_how_it_is_set_up_and_how_to_start_it() {
    let mut reviewer = definition("reviewer");
    reviewer.instructions = Some("Read the diff first.".to_owned());
    reviewer.model = Some("fast".to_owned());
    reviewer.effort = Some(ReasoningEffort::parse("high").unwrap());
    reviewer.read_only = true;
    reviewer.commands = Some(vec!["job".to_owned(), "context".to_owned()]);
    reviewer.skills = vec!["docs-prose".to_owned()];
    reviewer.limits.requests = Some(40);
    reviewer.limits.cost_micros = Some(2_500_000);
    let agents = agents(
        json!({ "models": { "fast": "openai/gpt-5-mini" } }),
        vec![reviewer],
    );

    let section = section(&agents).unwrap();

    let [entry] = &section.entries[..] else {
        panic!("one entry for one definition: {section:?}")
    };
    assert_eq!(entry.name, "reviewer");
    assert_eq!(entry.text, "Read the diff first.");
    assert_eq!(entry.insert, "/agents start --agent reviewer ");
    let facts: Vec<(&str, &str)> = entry
        .facts
        .iter()
        .map(|(label, says)| (label.as_str(), says.as_str()))
        .collect();
    assert_eq!(
        facts[..5],
        [
            ("Model", "openai/gpt-5-mini, with high effort"),
            ("Access", "reads the project and cannot change it"),
            ("Commands", "job, context"),
            ("Limit", "40 requests, $2.50"),
            ("Skills", "docs-prose"),
        ]
    );
    assert_eq!(facts[5].0, "File");
}

#[test]
fn a_file_is_named_from_the_project_or_from_the_home() {
    let mut agents = agents(json!({}), Vec::new());
    agents.settings.dirs.home = Some(PathBuf::from("/home/ada"));
    agents.settings.dirs.project_root = Some(PathBuf::from("/home/ada/work"));
    let at = |path: &str| place(&agents, Path::new(path));

    assert_eq!(
        at("/home/ada/work/.servo/agents/a.md"),
        ".servo/agents/a.md"
    );
    assert_eq!(at("/home/ada/.servo/agents/a.md"), "~/.servo/agents/a.md");
    assert_eq!(at("/etc/agents/a.md"), "/etc/agents/a.md");
}

#[test]
fn the_section_stays_without_agents_and_goes_when_agents_are_off() {
    let none = section(&agents(json!({}), Vec::new())).unwrap();
    assert!(none.entries.is_empty());
    assert!(none.empty.contains(".servo/agents/"));

    let off = agents(json!({ "max_depth": 0 }), vec![definition("reviewer")]);
    assert_eq!(section(&off), None);
}

#[test]
fn long_instructions_are_cut_at_a_line() {
    let text = "ééééééé\n".repeat(TEXT_MAX);
    let kept = cut(&text);
    assert!(kept.len() < TEXT_MAX + 64);
    assert!(kept.ends_with("ééééééé\n\nThe rest is in the file."));
}

#[test]
fn a_program_says_that_the_user_is_asked_first() {
    let section = section(&crate::testing::with_programs(None)).unwrap();
    let codex = section.entries.last().unwrap();
    assert_eq!(codex.name, "codex");
    assert_eq!(codex.insert, "/agents start --agent codex ");
    assert!(codex.facts[0].1.contains("asked"), "{codex:?}");
}
