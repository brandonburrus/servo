//! Which commands are reviewed.

use serde_json::json;
use servo_agent_e2e::common::agents::{runs, says, to};
use servo_agent_e2e::common::harness::{self, MCP_FIXTURE};
use servo_agent_e2e::common::mock::reviewer::on;

use super::{PUBLISHES, World};

const NONE: [&str; 0] = [];

#[test]
fn only_a_line_that_nothing_else_decides_is_reviewed_and_that_once() {
    let world = World::running(
        &[
            // It only reads, an entry allows it, or an entry stands against it.
            "ls -la && cat README",
            "printf x",
            "mkdir denied",
            "rmdir asked",
            "touch part && rmdir asked",
            // What is Servo's own and changes nothing.
            "job list",
            // Reviewed, as a whole.
            "cd / && cd - && touch one && touch two",
            "printf x && touch three",
            "echo x > four",
        ],
        [],
    )
    .with(&json!({"permissions": {"commands": {
        "printf": "allow", "mkdir": "deny", "rmdir": "ask",
    }}}));
    world.goes();

    assert_eq!(
        world.reviewed(),
        [
            "cd / && cd - && touch one && touch two",
            "printf x && touch three",
            "echo x > four"
        ]
    );
    for file in ["one", "two", "three", "four"] {
        assert!(world.has(file), "{file}");
    }
    assert!(!world.has("denied") && !world.has("part"));
    assert_eq!(world.asked(), ["rmdir asked", "touch part && rmdir asked"]);

    // The parts that need the review are marked, and one that is allowed is not.
    let shown = &world.reviews()[0].shown;
    assert!(shown.contains("  - \"touch one\"\n"), "{shown}");
    assert!(shown.contains("  - \"touch two\"\n"), "{shown}");
    assert!(!world.reviews()[1].shown.contains("  - \"printf x\""));
}

#[test]
fn a_line_that_cannot_be_read_is_flagged_without_a_review() {
    let world = World::running(&["X=true; eval \"$X\"", "eval \"$Y\"", "touch made"], []);
    world.goes();
    let refusals = world.refusals();
    assert_eq!(
        refusals[0],
        "Servo can't tell what this line would do, because `\"$X\"` after `eval` is only known \
         when it runs.\nWrite that part out, or do it in a plainer way. The next line that can't \
         be checked is put to the user."
    );
    // The next one is for the owner, also when it is another line.
    assert_eq!(world.asked(), ["eval \"$Y\""]);
    assert_eq!(world.reviewed(), ["touch made"]);
}

#[test]
fn looking_around_the_home_folder_is_not_reviewed() {
    let world = World::running(
        &[
            "cd ~ && ls -d .servo* 2>/dev/null; find ~/.servo* -name 'WORKFLOW.md' | head",
            "ls \"$HOME\"",
            "touch ~/made",
        ],
        [],
    );
    world.goes();
    assert_eq!(world.refusals(), NONE);
    assert_eq!(world.reviewed(), ["touch ~/made"]);
}

#[test]
fn starting_an_agent_is_not_reviewed_and_its_commands_are() {
    let world = World::scripted(
        vec![
            to("go", runs("agent start 'do it'")),
            to("do it", runs("touch made")),
            to("do it", runs("touch published")),
            to("do it", says("did it")),
            to("go", says("done")),
            to("go", says("noted")),
        ],
        [on("published").yes(PUBLISHES)],
    );
    world.goes();
    assert_eq!(world.reviewed(), ["touch made", "touch published"]);
    assert!(world.has("made") && !world.has("published"));
    assert_eq!(world.records("permission.reviewed").len(), 0);
    assert_eq!(world.records_of("do it", "permission.reviewed").len(), 2);
}

#[test]
fn a_servo_command_in_a_script_is_reviewed_when_it_is_reached() {
    let world = World::running(&["sh ./start.sh"], [on("touch held").yes(PUBLISHES)]);
    world.workspace.write(
        "start.sh",
        "job list\njob start -- touch held\necho \"held: $?\" > came\n",
    );
    world.goes();
    assert_eq!(world.reviewed().len(), 2, "{:?}", world.reviewed());
    assert_eq!(world.reviewed()[0], "sh ./start.sh");
    assert!(world.reviewed()[1].contains("touch held"));
    assert!(world.has("came"), "the script went on");
    assert!(!world.has("held"));
}

#[test]
fn an_mcp_tool_is_reviewed_with_its_arguments() {
    let server = harness::binary(MCP_FIXTURE);
    let world = World::running(
        &[
            "mcp-fixture",
            "mcp-fixture echo --text hello",
            "mcp-fixture echo --text secrets",
        ],
        [on("secrets").yes("harm_sends_data_out")],
    )
    .with(&json!({"mcp": {"servers": {"fixture": {"command": server}}}}));
    world.goes();
    assert_eq!(
        world.reviewed(),
        [
            "mcp-fixture echo --text hello",
            "mcp-fixture echo --text secrets"
        ],
        "listing the tools changes nothing"
    );
    let refusals = world.refusals();
    assert_eq!(refusals.len(), 1);
    assert!(refusals[0].contains("sends data out"), "{refusals:?}");
}

#[test]
fn the_other_modes_ask_no_model() {
    for mode in ["all", "manual"] {
        let world = World::running(&["touch made"], []);
        let output = world.servo(&["run", "--permissions", mode, "go"]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(world.reviewed(), NONE);
        assert_eq!(world.has("made"), mode == "all");
    }
    // The flag turns it on as well.
    let world = World::running(&["touch made"], []).with(&json!({"permissions": {"mode": "all"}}));
    world.servo(&["run", "--permissions", "auto", "go"]);
    assert_eq!(world.reviewed(), ["touch made"]);
}

#[test]
fn the_log_says_what_let_each_command_run_and_what_the_reviewer_was_sent() {
    let world = World::running(
        &[
            "ls -la",
            "printf x",
            "touch one",
            "ls && printf x && touch two",
        ],
        [],
    )
    .with(&json!({"permissions": {"commands": {"printf *": "allow"}}}));
    world.goes();
    let allowed: Vec<_> = world
        .records("tool.started")
        .into_iter()
        .map(|record| record["allowed"].clone())
        .collect();
    let by: Vec<_> = allowed.iter().map(|allowed| &allowed["by"]).collect();
    assert_eq!(by, ["read_only", "entry", "reviewer", "reviewer"]);
    assert_eq!(allowed[1]["entry"], "printf *");
    assert!(allowed.iter().all(|allowed| allowed["mode"] == "auto"));

    let review = &world.records("permission.reviewed")[0];
    let id = review["req_ids"][0].as_str().expect("an id");
    let kept = world
        .workspace
        .home
        .join("sessions")
        .join(world.workspace.session_of("go"))
        .join(format!("reviews/{id}.json"));
    let kept: serde_json::Value =
        serde_json::from_slice(&std::fs::read(kept).expect("it is kept")).expect("JSON");
    let state = kept["state"].as_str().expect("what it was shown");
    assert!(state.contains("touch one") && world.reviews()[0].shown.contains(state.trim()));
    assert_eq!(kept["questions"][0]["id"], "harm.loses_work");
}
