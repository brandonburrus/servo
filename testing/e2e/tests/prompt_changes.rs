//! What a stored session is sent once its skills and context files have changed: the shipped
//! binary has to leave everything it sent before as it was, so that a provider's cache and
//! Claude's thinking stay, and still have the model know.

#![cfg(unix)]

use std::path::Path;

use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::mock::messages::signature_of;
use servo_agent_e2e::common::scenario::Reply;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
    std::fs::write(path, text).expect("the file");
}

fn skill(home: &Path, name: &str, about: &str) {
    write(
        &home.join(format!(".servo/skills/{name}/SKILL.md")),
        &format!("---\nname: {name}\ndescription: {about}\n---\n\nDo it.\n"),
    );
}

fn run(home: &Path, args: &[&str]) -> String {
    let output = harness::command(home, "")
        .env_remove("SERVO_MODEL")
        .env_remove("SERVO_BASE_URL")
        .env_remove("SERVO_API_KEY_ENV")
        .args(args)
        .output()
        .expect("servo runs");
    let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let (stdout, stderr) = (said(&output.stdout), said(&output.stderr));
    assert!(output.status.success(), "servo {args:?}: {stdout}{stderr}");
    stdout + &stderr
}

/// The messages of a request without its cache markers, which move with its end.
fn messages(request: &Value) -> Vec<Value> {
    let mut messages = request["messages"].as_array().expect("messages").clone();
    for message in &mut messages {
        for block in message["content"].as_array_mut().into_iter().flatten() {
            block
                .as_object_mut()
                .expect("a block")
                .remove("cache_control");
        }
    }
    messages
}

#[test]
fn a_resumed_session_keeps_its_prompt_and_thinking_and_hears_what_changed() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let home = home.path();
    let thought = |thought: &str| Reply {
        reasoning: Some(thought.to_owned()),
        text: Some("Done.".to_owned()),
        ..Reply::default()
    };
    let mock = Mock::start(vec![thought("one"), thought("two"), thought("three")]);
    write(
        &home.join(".servo/config.json"),
        &json!({
            "model": {"default": "anthropic/claude-opus-5-6"},
            "providers": {"anthropic": {
                "api": "messages",
                "base_url": mock.base_url(),
                "api_key_env": "MOCK_API_KEY",
            }},
        })
        .to_string(),
    );
    skill(home, "review", "Review a change");
    write(&home.join(".servo/AGENTS.md"), "Use tabs.\n");

    run(home, &["run", "first"]);
    skill(home, "deploy", "Ship it");
    write(&home.join(".servo/AGENTS.md"), "Use spaces.\n");
    let second = run(home, &["run", "-r", "second"]);
    std::fs::remove_dir_all(home.join(".servo/skills/review")).expect("the skill goes");
    run(home, &["run", "-r", "third"]);
    assert_eq!(mock.failures(), Vec::<String>::new());
    assert!(
        !second.contains("cache") && !second.contains("deploy"),
        "{second}"
    );

    let requests = mock.requests();
    let [first, second, third] = &requests[..] else {
        panic!("three requests: {requests:?}");
    };
    assert_eq!(first["system"], second["system"]);
    assert_eq!(first["system"], third["system"]);
    assert_eq!(first["tools"], third["tools"]);
    let (first, second, third) = (messages(first), messages(second), messages(third));
    assert!(second.starts_with(&first) && third.starts_with(&second));

    let sent = json!(third).to_string();
    for kept in ["one", "two"] {
        assert!(sent.contains(&signature_of(kept)), "{kept}: {sent}");
    }
    let told = json!(second[first.len()..]).to_string();
    for part in [
        "New skill:",
        "deploy: Ship it",
        "Changed context file",
        "Use spaces.",
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
    assert!(
        !told.contains("review") && !told.contains("Use tabs."),
        "{told}"
    );
    let told = json!(third[second.len()..]).to_string();
    assert!(
        told.contains("skill review") && !told.contains("deploy"),
        "{told}"
    );

    let stored = std::fs::read_dir(home.join(".servo/sessions")).expect("the sessions");
    let mut ids = stored.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
    let id = ids.find(|id| !id.starts_with('.')).expect("a session");
    let page = run(home, &["session", "export", &id]);
    assert!(!page.contains("Use spaces."), "{page}");
}
