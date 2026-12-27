//! What happens when there is no review.

use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::json;
use servo_agent_e2e::common::agents::wait_until;
use servo_agent_e2e::common::mock::reviewer::on;

use super::World;

#[test]
fn a_review_that_fails_goes_to_the_owner_and_not_back_to_the_agent() {
    let world = World::running(
        &[
            "touch refused",
            "touch garbled",
            "touch short",
            "touch made",
        ],
        [
            on("refused").fails(403),
            on("garbled").says("not json"),
            on("short").says(r#"{"answers": {}}"#),
        ],
    );
    let output = world.goes();
    assert_eq!(world.results(), ["failed", "failed", "failed", "allow"]);
    assert_eq!(
        world.asked(),
        ["touch refused", "touch garbled", "touch short"]
    );
    for refusal in world.refusals() {
        assert!(!refusal.contains("Find a safer way"), "{refusal}");
    }
    assert!(!world.has("refused") && !world.has("garbled") && world.has("made"));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("touch refused (not reviewed)"), "{said}");
}

#[test]
fn a_run_told_to_fail_on_a_question_fails_when_the_reviewer_is_down() {
    let world = World::running(&["touch made"], [on("made").fails(403)]);
    let output = world.servo(&["run", "--on-ask", "fail", "go"]);
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert_eq!(world.mock.received(), 1);
}

#[test]
fn a_reviewer_that_cannot_be_used_stops_the_start_and_says_which_role_it_is() {
    for (more, words) in [
        (
            json!({"providers": {"jev": {"api_key_env": "NOT_SET"}}}),
            &["model.permissions", "NOT_SET"][..],
        ),
        (
            json!({"reviewer": {"disabled": true}}),
            &["reviewer plugin"],
        ),
    ] {
        let said = World::running(&[], []).with(&more).refuses(&["run", "go"]);
        for word in words {
            assert!(said.contains(word), "{more}: {said}");
        }
    }

    let priceless = json!({"providers": {"mock": {"models": {"scenario": {
        "pricing": {"input_per_mtok": 1, "output_per_mtok": 1}
    }}}}});
    let world = World::running(&[], []).with(&priceless);
    let said = world.refuses(&["run", "--max-cost", "1", "go"]);
    assert!(
        said.contains(super::JEV) && said.contains("price"),
        "{said}"
    );
}

#[test]
fn an_interrupt_during_a_review_runs_nothing_and_asks_nothing() {
    let world = World::running(&["touch made"], [on("made").after(Duration::from_secs(20))]);
    let mut servo = world
        .command(&["run", "go"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("servo starts");
    wait_until("a review", || !world.reviews().is_empty());
    let interrupted = Command::new("kill")
        .args(["-INT", &servo.id().to_string()])
        .status()
        .expect("kill runs");
    assert!(interrupted.success());
    let ended = servo.wait().expect("it ends");
    assert!(!ended.success());
    assert!(!world.has("made"));
    assert!(world.asked().is_empty());
    assert_eq!(world.mock.received(), 1);
}
