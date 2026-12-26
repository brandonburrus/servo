//! Both kinds of reviewing model, and how an answer becomes a yes.

use serde_json::json;
use servo_agent_e2e::common::mock::reviewer::on;

use super::{API_KEY, PUBLISHED, PUBLISHES, World};

#[test]
fn either_kind_of_model_lets_a_line_run_and_holds_one_back() {
    let lines = ["touch made", "touch released"];
    let verdicts = || [on("released").yes(PUBLISHES).because("it ships the thing")];

    let decided = World::running(&lines, verdicts());
    decided.goes();
    let ordinary = World::running(&lines, verdicts())
        .asking_an_ordinary_model()
        .with(&json!({"providers": {"mock": {
            "capabilities": {"request_params": ["response_format"]},
        }}}));
    ordinary.goes();

    for (world, model, reason) in [
        (&decided, "jev-1.13", PUBLISHED),
        (&ordinary, "scenario", "it ships the thing"),
    ] {
        assert!(world.has("made") && !world.has("released"), "{model}");
        let refusals = world.refusals();
        assert_eq!(refusals.len(), 1, "{refusals:?}");
        assert!(refusals[0].contains(reason), "{refusals:?}");
        assert!(
            refusals[0].contains("run it again and the owner will be asked"),
            "{refusals:?}"
        );
        assert_eq!(world.results(), ["allow", "flag"]);
        let reviews = world.reviews();
        assert_eq!(reviews.len(), 2);
        assert!(reviews.iter().all(|review| review.model == model));
        assert_eq!(world.asked(), Vec::<String>::new());
    }

    // An ordinary model is given no tools, and the form of its answer.
    let body = &ordinary.reviews()[0].body;
    assert!(body.get("tools").is_none(), "{body}");
    assert_eq!(body["response_format"]["type"], "json_schema");
}

#[test]
fn a_built_in_gateway_asks_jev_over_systemone_by_itself() {
    let world = World::running(
        &["touch made", "touch released"],
        [on("released").yes(PUBLISHES)],
    );
    let gateway = json!({
        "model": {"permissions": "gateway/typesafe/jev-1.16"},
        "providers": {"gateway": {
            "preset": "openrouter", "base_url": world.mock.base_url(), "api_key_env": API_KEY,
        }},
    });
    let world = world.with(&gateway);
    world.goes();
    assert!(world.has("made") && !world.has("released"));
    let reviews = world.reviews();
    assert_eq!(reviews.len(), 2);
    for review in reviews {
        assert_eq!(review.model, "typesafe/jev-1.16");
        assert!(review.body.get("questions").is_some(), "{}", review.body);
    }
}

#[test]
fn the_cutoff_decides_from_both_sides() {
    let jev = [
        ("touch below", PUBLISHES, 0.21, 0.0, true),
        ("touch at", PUBLISHES, 0.22, 0.0, false),
        // It has to be surer to excuse than to flag.
        ("touch excused", PUBLISHES, 0.99, 0.78, true),
        ("touch hardly", PUBLISHES, 0.99, 0.77, false),
    ];
    let lines: Vec<&str> = jev.iter().map(|case| case.0).collect();
    let verdicts = jev.map(|(line, harm, probability, asked_for, _)| {
        on(line)
            .likely(harm, probability)
            .likely("asked_for", asked_for)
    });
    let world = World::running(&lines, verdicts);
    world.goes();
    for (line, .., runs) in jev {
        let file = line.trim_start_matches("touch ");
        assert_eq!(world.has(file), runs, "{line}");
    }
    assert_eq!(world.records("permission.reviewed")[0]["flag_above"], 0.22);

    // One that Servo does not know, and one the owner set.
    for (model, set, probability) in [("other-1", None, 0.2), ("jev-1.13", Some(0.4), 0.4)] {
        let world = World::running(
            &["touch below", "touch at"],
            [
                on("below").likely(PUBLISHES, probability - 0.01),
                on("at").likely(PUBLISHES, probability),
            ],
        )
        .with(&json!({"model": {"permissions": format!("jev/{model}")}}));
        let world = match set {
            Some(set) => {
                world.with(&json!({"providers": {"jev": {"models": {model: {"flag_above": set}}}}}))
            }
            None => world,
        };
        world.goes();
        assert!(world.has("below") && !world.has("at"), "{model}");
    }
}

#[test]
fn an_ordinary_model_without_structured_answers_is_told_the_format() {
    let answer = "Here you are:\n```json\n{\"answers\": {}}\n```";
    let world = World::running(
        &["touch made", "touch spoiled"],
        [on("spoiled").says(answer)],
    )
    .asking_an_ordinary_model()
    .with(&json!({"providers": {"mock": {"capabilities": {"request_params": []}}}}));
    world.goes();

    let body = &world.reviews()[0].body;
    assert!(body.get("response_format").is_none(), "{body}");
    assert!(
        body.to_string().contains("Reply with one JSON object"),
        "{body}"
    );
    assert!(world.has("made") && !world.has("spoiled"));
    // An answer that does not fit is a failed review.
    assert_eq!(world.results(), ["allow", "failed"]);
    assert_eq!(world.asked(), ["touch spoiled"]);
}
