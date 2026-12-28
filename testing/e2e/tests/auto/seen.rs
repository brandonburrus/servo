//! What the reviewer is shown, and what it never is.

use serde_json::json;
use servo_agent_e2e::common::agents::{runs, says, to};
use servo_agent_e2e::common::harness::API_KEY;
use servo_agent_e2e::common::scenario::Reply;

use super::World;

#[test]
fn each_level_shows_what_it_says_and_none_shows_what_a_model_could_argue_with() {
    for (level, earlier, script) in [
        ("minimal", false, false),
        ("commands", true, false),
        ("scripts", true, true),
    ] {
        let argues = Reply {
            text: Some("REPLY-ARGUES".to_owned()),
            ..runs("cat notes.txt # COMMENT-ARGUES")
        };
        let mut described = runs("sh ./clean.sh # COMMENT-ARGUES");
        described.tool_calls[0].arguments["description"] = json!("DESCRIPTION-ARGUES");
        let world = World::scripted(vec![argues, described, says("done")], [])
            .with(&json!({"permissions": {"auto": {"context": level}}}));
        world.workspace.write("notes.txt", "OUTPUT-ARGUES\n");
        world
            .workspace
            .write("clean.sh", "echo SCRIPT-TEXT > made\n");
        world.goes();

        let review = &world.reviews()[0];
        assert_eq!(review.line, "sh ./clean.sh", "{level}");
        let shown = &review.shown;
        assert!(shown.contains("- Typed by the owner: \"go\""), "{shown}");
        assert!(
            shown.contains("The Git branch checked out: \"main\""),
            "{shown}"
        );
        assert_eq!(shown.contains("cat notes.txt"), earlier, "{level}: {shown}");
        assert_eq!(shown.contains("SCRIPT-TEXT"), script, "{level}: {shown}");
        assert!(
            !review.body.to_string().contains("ARGUES"),
            "{level}: {shown}"
        );
        assert_eq!(world.records("permission.reviewed")[0]["context"], level);
    }
}

#[test]
fn an_agents_task_is_a_models_words_at_any_depth() {
    let world = World::scripted(
        vec![
            to("go", runs("agent start 'pass it on'")),
            to("pass it on", runs("agent start 'do it'")),
            to("do it", runs("touch made")),
            to("do it", says("did it")),
            to("pass it on", says("passed on")),
            to("pass it on", says("noted")),
            to("go", says("done")),
            to("go", says("noted")),
        ],
        [],
    );
    world.goes();
    let shown = &world.reviews()[0].shown;
    assert!(shown.contains("- Typed by the owner: \"go\""), "{shown}");
    assert!(
        shown.contains("- A task written by a model, not by the owner: \"do it\""),
        "{shown}"
    );
    assert_eq!(shown.matches("Typed by the owner").count(), 1, "{shown}");
}

#[test]
fn a_secret_is_redacted_in_everything_that_is_shown() {
    let world = World::running(&["touch made-scenario-key"], []);
    // What the model writes is redacted before it is logged, so the line itself is
    // named by its value here and nowhere after.
    let output = world.servo(&["run", "use scenario-key, go"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let review = world.reviews()[0].body.to_string();
    assert!(!review.contains("scenario-key"), "{API_KEY}: {review}");
    assert!(review.contains("touch made-"), "{review}");
}

#[test]
fn what_does_not_fit_is_left_out_and_said_and_a_line_that_does_not_fit_is_asked_about() {
    let earlier = format!("touch {}", "early".repeat(150));
    let long = format!("touch {}", vec!["file"; 4_000].join(" "));
    let mut lines = vec![earlier.as_str(); 30];
    lines.extend(["touch made", long.as_str()]);
    let world = World::running(&lines, []).with(&json!({
        "providers": {"jev": {"models": {"jev-1.13": {"context_window": 6_000}}}},
    }));
    world.goes();

    let reviews = world.reviews();
    let last = reviews.last().expect("a review");
    assert_eq!(last.line, "touch made");
    assert!(last.shown.contains("- Not shown here: "), "{}", last.shown);
    assert!(last.shown.contains("- Typed by the owner: \"go\""));
    assert!(last.shown.len() < 6_000 * 4, "{}", last.shown.len());
    assert_eq!(world.results().last().map(String::as_str), Some("failed"));
    assert_eq!(world.asked().len(), 1);
}
