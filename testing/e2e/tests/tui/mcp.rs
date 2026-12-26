//! `/mcp` at a real terminal, with servers that are real programs.

use std::collections::HashSet;

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::says;

use super::*;

const DOWN: &str = "\u{1b}[B";
const ESC: &str = "\u{1b}";
const CTRL_K: &str = "\u{b}";

/// A home whose config has `servers`.
fn home(servers: Value) -> tempfile::TempDir {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join(".servo")).expect("the home");
    let config = json!({ "sandbox": { "mode": "none" }, "mcp": { "servers": servers } });
    std::fs::write(
        scratch.path().join(".servo/config.json"),
        config.to_string(),
    )
    .expect("the config");
    scratch
}

fn fixture() -> String {
    harness::binary(harness::MCP_FIXTURE).display().to_string()
}

fn starts(log: &Path) -> usize {
    std::fs::read_to_string(log).map_or(0, |log| log.lines().count())
}

fn servers(home: &Path) -> HashSet<String> {
    let config = std::fs::read_to_string(home.join(".servo/config.json")).expect("the config");
    let config: Value = serde_json::from_str(&config).expect("json");
    let servers = config["mcp"]["servers"].as_object().expect("servers");
    servers.keys().cloned().collect()
}

/// A person looks a prompt up in what the servers offer and sends it, then names a resource
/// in a message. The model reads both.
#[test]
fn a_prompt_is_found_filled_in_and_sent_and_a_resource_goes_with_a_message() {
    let scratch = home(json!({
        "docs": { "command": fixture(), "env": { "FIXTURE_OFFERS": "1" } },
    }));
    let has = |body: &str, text: &str| Reply {
        assert: Assert {
            body: Some(body.to_owned()),
            ..Assert::default()
        },
        ..says(text)
    };
    let mock = Mock::start(vec![
        has("142", "the pull request is reviewed"),
        has(
            r#"<resource server=\\"docs\\" uri=\\"guide://money\\"[^>]*>[^<]*Round once"#,
            "the guide is read",
        ),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/mcp\r");
    surface.wait_for("MCP servers");
    surface.wait_for("tools");
    surface.type_at("/");
    surface.type_at("review");
    surface.wait_for("docs: review");
    surface.type_at("\r");
    surface.settle(Duration::from_millis(300));
    surface.type_at("\r");
    surface.wait_for("/docs:review <number> [focus]");
    surface.type_at("\r");
    surface.wait_until_gone("MCP servers");
    surface.wait_for("/docs:review");
    surface.type_at("142\r");
    surface.wait_for("the pull request is reviewed");
    surface.wait_until_idle();

    surface.type_at("Follow @docs:guide://money \r");
    surface.wait_for("the guide is read");
    surface.wait_until_idle();
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// Servers are added, turned off, and removed on the page, and the one beside them is not
/// started again for it.
#[test]
fn servers_are_managed_on_the_page_while_the_others_go_on_running() {
    let logs = tempfile::TempDir::new().expect("a directory");
    let log = logs.path().join("starts");
    let scratch = home(json!({
        "steady": { "command": fixture(), "env": { "FIXTURE_START_LOG": log.display().to_string() } },
        "broken": { "command": fixture(), "env": { "FIXTURE_FAIL_START": "1" } },
    }));
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/mcp\r");
    surface.wait_for("Did not start");
    surface.wait_for("Needs you");
    surface.type_at("a");
    surface.wait_for("How do you reach it?");
    surface.type_at(DOWN);
    surface.type_at("\r");
    surface.wait_for("What starts it?");
    surface.type_at(&format!("{}\r", fixture()));
    surface.wait_for("Does it need a key?");
    surface.type_at("\r");
    surface.wait_for("What should it be called?");
    // The name it goes by is offered, and the person has another.
    surface.type_at("\u{15}second\r");
    surface.wait_for("Which projects can use it?");
    surface.type_at("\r");
    surface.wait_for("Added second to ~/.servo/config.json.");
    surface.wait_until_gone("Starting");

    surface.type_at(CTRL_K);
    surface.wait_for("Turn off");
    surface.type_at(DOWN);
    surface.type_at("\r");
    surface.wait_for("second is off. The model no longer sees it.");

    surface.type_at(CTRL_K);
    surface.wait_for("Turn on");
    surface.type_at(DOWN);
    surface.type_at("\r");
    surface.wait_for("Remove second?");
    surface.type_at(DOWN);
    surface.type_at("\r");
    surface.wait_for("Removed second.");
    surface.type_at(ESC);
    surface.wait_until_gone("Needs you");

    assert_eq!(
        servers(scratch.path()),
        ["steady".to_owned(), "broken".to_owned()].into()
    );
    assert_eq!(starts(&log), 1, "it ran on through three changes");
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}
