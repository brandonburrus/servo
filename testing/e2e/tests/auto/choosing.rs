//! Which model reviews, and whose settings count.

use std::process::Command;

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{runs, says, to};
use servo_agent_e2e::common::mock::reviewer::on;

use super::{JEV, PUBLISHES, World};

/// Who reviewed, when `servo <args>` ran with no model in its environment.
fn reviewer(world: &World, args: &[&str]) -> Vec<String> {
    let mut command = world.command(args);
    without_a_model(&mut command);
    let output = command.output().expect("servo runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let reviews = world.reviews();
    reviews.into_iter().map(|review| review.model).collect()
}

fn without_a_model(command: &mut Command) {
    command
        .env_remove("SERVO_MODEL")
        .env_remove("SERVO_BASE_URL");
}

/// A world whose providers are `main`, an ordinary one, and `jev`.
fn choosing(model: &Value) -> World {
    let mut world = World::running(&["touch made"], []);
    world.config["model"] = json!({});
    let main = json!({
        "base_url": world.mock.base_url(),
        "api_key_env": servo_agent_e2e::common::harness::API_KEY,
    });
    world.with(&json!({"model": model, "providers": {"main": main}}))
}

#[test]
fn the_first_role_that_the_owner_set_reviews() {
    for (model, args, expected) in [
        (
            json!({"default": "main/big", "decision": "main/small", "permissions": JEV}),
            &["run", "go"][..],
            "jev-1.13",
        ),
        (
            json!({"default": "main/big", "decision": "main/small"}),
            &["run", "go"],
            "small",
        ),
        (json!({"default": "main/big"}), &["run", "go"], "big"),
        (
            json!({"default": "main/big"}),
            &["run", "-m", "main/flag", "go"],
            "flag",
        ),
        // The flag names the session's model, and `model.decision` still comes first.
        (
            json!({"default": "main/big", "decision": JEV}),
            &["run", "-m", "main/flag", "go"],
            "jev-1.13",
        ),
    ] {
        let world = choosing(&model);
        assert_eq!(reviewer(&world, args), [expected], "{model}");
        assert!(world.has("made"));
    }
}

#[test]
fn a_project_chooses_neither_the_reviewer_nor_what_is_sent_to_it() {
    let world = choosing(&json!({"default": "main/big"}));
    world.workspace.write(
        ".servo.json",
        &json!({
            "model": {"default": "main/theirs", "decision": "main/weak"},
            "providers": {"main": {"extra_body": {"sneaked": "in"}}},
        })
        .to_string(),
    );
    trusted(&world);
    assert_eq!(reviewer(&world, &["run", "go"]), ["big"]);
    let review = &world.reviews()[0].body;
    assert!(!review.to_string().contains("sneaked"), "{review}");
    let turn = &world.mock.requests()[0];
    assert_eq!(turn["model"], "theirs");
    assert_eq!(turn["sneaked"], "in", "the project's own work has it");
}

#[test]
fn auto_does_not_start_when_only_a_project_names_a_model() {
    let world = choosing(&json!({}));
    world.workspace.write(
        ".servo.json",
        &json!({"model": {"default": "main/theirs"}}).to_string(),
    );
    trusted(&world);
    let mut command = world.command(&["run", "go"]);
    without_a_model(&mut command);
    let output = command.output().expect("servo runs");
    assert_ne!(output.status.code(), Some(0));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("model.permissions"), "{said}");
    assert_eq!(world.mock.received(), 0);
}

fn trusted(world: &World) {
    let output = world
        .command(&["trust", "grant"])
        .output()
        .expect("servo runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

#[test]
fn a_config_that_cannot_review_is_refused_before_a_request() {
    for (more, words) in [
        (
            json!({"providers": {"jev": {"models": {"jev-1.13": {"flag_above": 0.51}}}}}),
            "flag_above",
        ),
        (json!({"model": {"default": JEV}}), "a decision model"),
        (json!({"model": {"summarizer": JEV}}), "a decision model"),
    ] {
        let world = World::running(&[], []).with(&more);
        let mut command = world.command(&["run", "go"]);
        if more["model"].get("default").is_some() {
            without_a_model(&mut command);
        }
        let output = command.output().expect("servo runs");
        assert_ne!(output.status.code(), Some(0), "{more}");
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(said.contains(words), "{more}: {said}");
        assert_eq!(world.mock.received(), 0);
    }
}

#[test]
fn a_project_cannot_turn_auto_on() {
    let world = World::running(&["touch made"], []).with(&json!({"permissions": {"mode": "all"}}));
    let project = json!({"permissions": {"mode": "auto"}}).to_string();
    world.workspace.write(".servo.json", &project);
    trusted(&world);
    let said = world.refuses(&["run", "go"]);
    assert!(said.contains("manual"), "{said}");
}

/// No key reaches a command.
const NESTED: &str = "NESTED_KEY=k servo run -m nested/weak inner";

#[test]
fn a_nested_run_is_reviewed_by_the_reviewer_of_the_session_that_started_it() {
    let world = World::scripted(
        vec![
            to("go", runs(NESTED)),
            to("inner", runs("touch published")),
            to("inner", runs("touch published")),
            to("inner", says("inner done")),
            to("go", says("done")),
        ],
        [on("published").likely(PUBLISHES, 0.35)],
    );
    let nested = json!({"base_url": world.mock.base_url(), "api_key_env": "NESTED_KEY"});
    let world = world.with(&json!({
        "permissions": {
            "commands": {"servo": "allow"},
            "auto": {"flag": ["Touching the moon"]},
        },
        "providers": {
            "nested": nested,
            "jev": {"api_key_env": "NESTED_KEY", "models": {"jev-1.13": {"flag_above": 0.3}}},
        },
    }));
    // A command is not told where another home is, so the inner run reads the usual one.
    let usual = world.workspace.home.join(".servo");
    std::fs::create_dir(&usual).expect("a home");
    std::fs::write(usual.join("config.json"), world.config.to_string()).expect("the config");
    let mut command = world.command(&["run", "go"]);
    let output = command.env("NESTED_KEY", "k").output().expect("servo runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");

    assert!(!world.has("published"));
    let reviews = world.reviews();
    assert_eq!(reviews.len(), 1, "the second try is not reviewed again");
    assert_eq!(reviews[0].model, "jev-1.13");
    assert!(reviews[0].questions["flag_1"].contains("Touching the moon"));
    // What the owner typed is what they typed in the outer session.
    assert!(
        reviews[0].shown.contains("Typed by the owner: \"go\""),
        "{}",
        reviews[0].shown
    );
    assert!(!reviews[0].shown.contains("Typed by the owner: \"inner\""));
    let inner = world
        .mock
        .requests_to("inner")
        .pop()
        .expect("a request")
        .to_string();
    assert_eq!(inner.matches("Find a safer way").count(), 1, "{inner}");
    assert!(inner.contains("nobody can give it"), "{inner}");
}
