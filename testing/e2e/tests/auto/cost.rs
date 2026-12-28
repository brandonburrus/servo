//! What a review counts toward. The scripted reviewer says that each one read 1,000
//! tokens and wrote 10, and each of the working model's replies used one each way.

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{runs, says, to};

use super::World;

fn priced(world: World) -> World {
    let price = |per_million: u64| json!({"pricing": {"input_per_mtok": per_million, "output_per_mtok": per_million}});
    world.with(&json!({"providers": {
        "mock": {"models": {"scenario": price(1)}},
        // A thousand tokens cost a dollar.
        "jev": {"models": {"jev-1.13": price(1_000)}},
    }}))
}

/// `sh ./both.sh` calls two Servo commands that are reviewed, and no entry reviews it.
fn two_commands(world: World) -> World {
    world.workspace.write(
        "both.sh",
        "job start -- touch first\njob start -- touch second\n",
    );
    world.with(&json!({"permissions": {"commands": {"sh ./both.sh": "allow"}}}))
}

#[test]
fn a_review_counts_in_tokens_and_cost_and_not_as_a_request() {
    let lines = ["touch one", "touch two"];
    // Three requests of the working model, whatever the two reviews were.
    let world = World::running(&lines, []);
    let output = world.servo(&["run", "--max-requests", "3", "go"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");

    for (flag, limit) in [("--max-tokens", "1500"), ("--max-cost", "1.5")] {
        let world = priced(World::running(&lines, []));
        let output = world.servo(&["run", flag, limit, "go"]);
        assert_eq!(output.status.code(), Some(4), "{flag}: {output:?}");
        // The second review was on its way before the limit was reached.
        assert_eq!(world.reviews().len(), 2, "{flag}");
    }
}

#[test]
fn usage_shows_the_reviewer_as_its_own_model_also_after_a_resume() {
    let world = priced(World::running(&["touch one"], []));
    world.goes();
    let world = world.next(vec![runs("touch two"), says("done")], []);
    world.servo(&["run", "-r", "go on"]);

    let output = world.servo(&["usage", "--json"]);
    let usage: Value = serde_json::from_slice(&output.stdout).expect("json");
    let rows = usage["rows"].as_array().expect("rows");
    let of = |model: &str| {
        rows.iter()
            .find(|row| row.to_string().contains(model))
            .unwrap_or_else(|| panic!("{model}: {usage}"))
    };
    assert_eq!(of("scenario")["requests"], 4, "{usage}");
    assert_eq!(of("jev-1.13")["requests"], 0, "{usage}");
    assert!(of("jev-1.13").to_string().contains("2000"), "{usage}");
}

#[test]
fn a_limit_reached_in_the_middle_of_a_script_stops_its_next_command() {
    // One review passes this limit. A request costs next to nothing, however long the
    // system prompt gets.
    let world = two_commands(priced(World::running(&["sh ./both.sh"], [])));
    let output = world.servo(&["run", "--max-cost", "0.5", "go"]);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(world.reviewed().len(), 1, "{:?}", world.reviewed());
    assert!(!world.has("second"));

    // The limit of the session above holds in an agent.
    let world = two_commands(priced(World::scripted(
        vec![
            to("go", runs("agent start 'do it'")),
            to("do it", runs("sh ./both.sh")),
            to("do it", says("did it")),
            to("go", says("done")),
            to("go", says("noted")),
        ],
        [],
    )));
    let output = world.servo(&["run", "--max-cost", "0.5", "go"]);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(world.reviewed().len(), 1, "{:?}", world.reviewed());
    assert!(!world.has("second"));
}
