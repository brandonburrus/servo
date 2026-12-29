//! `auto` for an owner who set no mode: it reviews as the one that is set does, and a
//! reviewer that cannot work never stops a session from starting.

use serde_json::json;
use servo_agent_e2e::common::agents::stderr;
use servo_agent_e2e::common::mock::reviewer::on;

use super::{PUBLISHED, PUBLISHES, World};

/// The world of [`World::running`], where the owner set no mode.
fn unset(mut world: World) -> World {
    world.config["permissions"] = json!({});
    world.with(&json!({}))
}

#[test]
fn without_a_mode_a_model_checks_commands() {
    let world = unset(World::running(
        &["touch released", "touch made"],
        [on("released").yes(PUBLISHES)],
    ));
    world.goes();
    assert_eq!(world.reviewed(), ["touch released", "touch made"]);
    assert!(!world.has("released") && world.has("made"));
    assert!(world.refusals()[0].contains(PUBLISHED));
}

#[test]
fn a_run_that_no_model_can_check_stops_before_it_costs_anything() {
    let no_key = json!({"providers": {"jev": {"api_key_env": "NOT_SET"}}});
    let world = unset(World::running(&["touch made"], [])).with(&no_key);
    let output = world.servo(&["run", "go"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(world.mock.received(), 0);
    let said = stderr(&output);
    assert!(said.contains("NOT_SET"), "{said}");
    assert!(said.contains("--permissions all"), "{said}");

    let output = world.servo(&["run", "--permissions", "all", "go"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(world.has("made"));
}

#[test]
fn without_the_plugin_everything_runs_and_nothing_is_said() {
    let off = json!({"reviewer": {"disabled": true}});
    let world = unset(World::running(&["touch made"], [])).with(&off);
    let said = stderr(&world.goes());
    assert!(world.has("made"));
    assert!(world.reviews().is_empty());
    assert!(
        !said.contains("check") && !said.contains("review"),
        "{said}"
    );
}

#[test]
fn a_project_cannot_turn_the_default_off() {
    let world = unset(World::running(&[], []));
    let theirs = json!({"permissions": {"mode": "all"}});
    world.workspace.write(".servo.json", &theirs.to_string());
    let said = world.refuses(&["run", "go"]);
    assert!(said.contains("permissions.mode"), "{said}");
}
