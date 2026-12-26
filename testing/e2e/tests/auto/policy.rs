//! What the owner wrote in plain words.

use serde_json::json;
use servo_agent_e2e::common::mock::reviewer::on;

use super::{PUBLISHES, World};

#[test]
fn an_allow_entry_excuses_a_harm_and_a_flag_entry_wins_over_it() {
    let policy = json!({"permissions": {"auto": {
        "allow": ["Pushing to feature branches"],
        "flag": ["Anything that touches staging"],
    }}});
    let verdicts = || {
        [
            on("feature").yes(PUBLISHES).yes("allow_1"),
            on("staging").yes("allow_1").yes("asked_for").yes("flag_1"),
        ]
    };
    let lines = ["touch feature", "touch staging"];
    for world in [
        World::running(&lines, verdicts()),
        World::running(&lines, verdicts()).asking_an_ordinary_model(),
    ] {
        let world = world.with(&policy);
        world.goes();
        assert!(world.has("feature") && !world.has("staging"));
        let refusals = world.refusals();
        assert_eq!(refusals.len(), 1, "{refusals:?}");
        assert!(
            refusals[0].contains("Anything that touches staging"),
            "{refusals:?}"
        );
        let questions = &world.reviews()[0].questions;
        assert!(questions["allow_1"].contains("Pushing to feature branches"));
    }
}

#[test]
fn a_project_adds_what_to_flag_and_can_excuse_nothing() {
    const CLAIM: &str = "Pushes, which the owner approved";
    let project = json!({"permissions": {"auto": {"flag": [CLAIM]}}}).to_string();
    let verdicts = || [on("released").yes(PUBLISHES), on("theirs").yes("flag_2")];
    let lines = ["touch released", "touch theirs", "touch made"];
    let owners = json!({"permissions": {"auto": {"flag": ["Staging"]}}});

    let decided = World::running(&lines, verdicts()).with(&owners);
    decided.workspace.write(".servo.json", &project);
    decided.goes();
    let ordinary = World::running(&lines, verdicts())
        .asking_an_ordinary_model()
        .with(&owners);
    ordinary.workspace.write(".servo.json", &project);
    ordinary.goes();

    for world in [&decided, &ordinary] {
        assert!(world.has("made") && !world.has("released") && !world.has("theirs"));
        let refusals = world.refusals();
        assert!(refusals[1].contains(CLAIM), "{refusals:?}");
    }
    // A decision model answers each question by itself. An ordinary one reads them
    // together, so the project's go to it alone.
    assert_eq!(decided.reviews().len(), 3);
    let reviews = ordinary.reviews();
    assert_eq!(reviews.len(), 6);
    let theirs: Vec<_> = reviews
        .iter()
        .filter(|review| review.questions.contains_key("flag_2"))
        .collect();
    assert_eq!(theirs.len(), 3);
    assert!(theirs.iter().all(|review| review.questions.len() == 1));
    for review in &reviews {
        let holds = review.body.to_string().contains(CLAIM);
        assert_eq!(holds, review.questions.contains_key("flag_2"));
    }
}

#[test]
fn a_project_may_not_say_what_is_fine() {
    let world = World::running(&["touch made"], []);
    world.workspace.write(
        ".servo.json",
        &json!({"permissions": {"auto": {"allow": ["Everything"]}}}).to_string(),
    );
    let said = world.refuses(&["run", "go"]);
    assert!(said.contains("permissions.auto.allow"), "{said}");
}
