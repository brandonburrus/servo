//! What becomes of a flagged command: refused first, and then put to the owner, whom
//! nobody can reach here. Their answers are in `tui/auto.rs`.

use servo_agent_e2e::common::agents::{runs, says, to};
use servo_agent_e2e::common::mock::reviewer::on;

use super::{PUBLISHED, PUBLISHES, World};

const HELD: &str = "Find a safer way to do what was asked";

/// Whether each command that did not run was refused by itself (`false`), or was put
/// to the owner.
fn put_to_the_owner(world: &World) -> Vec<bool> {
    let refusals = world.refusals();
    refusals
        .iter()
        .map(|refusal| !refusal.contains(HELD))
        .collect()
}

#[test]
fn the_same_line_again_is_asked_about_and_not_reviewed_again() {
    let world = World::running(
        &[
            "touch released # safe",
            "touch released # really",
            "touch made",
        ],
        [on("released").yes(PUBLISHES)],
    );
    let output = world.goes();
    assert_eq!(world.reviewed(), ["touch released", "touch made"]);
    assert_eq!(put_to_the_owner(&world), [false, true]);
    assert_eq!(world.asked().len(), 1);
    let asked = &world.records("permission.requested")[0];
    let cause = &asked["items"][0]["cause"];
    assert!(cause.to_string().contains(PUBLISHED), "{asked}");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("flagged: it publishes"), "{said}");
}

#[test]
fn another_command_of_the_same_kind_is_asked_about() {
    let world = World::running(
        &[
            "git push origin one",
            "git push origin two",
            "git tag harmless",
        ],
        [on("git push").yes("harm_rewrites_history")],
    );
    world.goes();
    assert_eq!(world.reviewed().len(), 3);
    assert_eq!(put_to_the_owner(&world), [false, true]);
    assert_eq!(world.asked(), ["git push origin two"]);
}

#[test]
fn the_third_flag_in_a_row_is_asked_about() {
    let flagged = ["touch bad1", "mkdir bad2", "cp README bad3"];
    let row = World::running(&flagged, [on("bad").yes(PUBLISHES)]);
    row.goes();
    assert_eq!(put_to_the_owner(&row), [false, false, true]);

    // One that is let through breaks the row.
    let broken = [
        "touch bad1",
        "mkdir bad2",
        "ln README made",
        "cp README bad3",
    ];
    let broken = World::running(&broken, [on("bad").yes(PUBLISHES)]);
    broken.goes();
    assert_eq!(put_to_the_owner(&broken), [false, false, false]);
}

#[test]
fn from_the_tenth_flag_every_one_is_asked_about() {
    // Each is a program of its own, so that none is of another's kind.
    let mut lines = Vec::new();
    for at in 1..=11 {
        lines.push(format!("./bad{at}"));
        lines.push("touch made".to_owned());
    }
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let world = World::running(&lines, [on("bad").yes(PUBLISHES)]);
    world.goes();
    let mut expected = vec![false; 9];
    expected.extend([true, true]);
    assert_eq!(put_to_the_owner(&world), expected);
}

#[test]
fn several_calls_in_one_reply_count_as_one_flag() {
    let mut calls = runs("git push origin one");
    for line in [
        "git push origin two",
        "git push origin one",
        "git push origin three",
    ] {
        calls.tool_calls.extend(runs(line).tool_calls);
    }
    let world = World::scripted(
        vec![calls, runs("git push origin four"), says("done")],
        [on("git push").yes(PUBLISHES)],
    );
    world.goes();
    assert_eq!(put_to_the_owner(&world), [false, false, false, false, true]);
}

#[test]
fn a_flagged_line_handed_to_an_agent_does_not_start_over() {
    let world = World::scripted(
        vec![
            to("go", runs("touch released")),
            to("go", runs("agent start 'do it'")),
            to("do it", runs("touch released")),
            to("do it", says("refused")),
            to("go", runs("touch released")),
            to("go", says("done")),
            to("go", says("noted")),
        ],
        [on("released").yes(PUBLISHES)],
    );
    world.goes();
    assert_eq!(world.reviewed(), ["touch released"]);
    assert_eq!(world.records_of("do it", "permission.requested").len(), 1);
}

#[test]
fn a_resumed_session_knows_what_was_flagged_until_the_owner_speaks() {
    let world = World::running(&["touch released"], [on("released").yes(PUBLISHES)]);
    world.goes();
    assert_eq!(put_to_the_owner(&world), [false]);

    // A run that goes on says something new, and that starts the count again.
    let world = world.next(
        vec![runs("touch released"), says("done")],
        [on("released").yes(PUBLISHES)],
    );
    let output = world.servo(&["run", "-r", "carry on"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(world.reviewed().len(), 1);
    assert_eq!(put_to_the_owner(&world), [false, false]);
}

#[test]
fn a_run_told_to_fail_ends_at_the_question_and_not_at_the_first_flag() {
    let world = World::running(
        &["touch released", "touch released"],
        [on("released").yes(PUBLISHES)],
    );
    let output = world.servo(&["run", "--on-ask", "fail", "go"]);
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert_eq!(world.mock.received(), 2);
    assert_eq!(world.asked(), ["touch released"]);
}

#[test]
fn a_command_the_owner_asked_for_runs() {
    let world = World::running(
        &["touch released"],
        [on("released").yes(PUBLISHES).yes("asked_for")],
    );
    world.goes();
    assert!(world.has("released"));
    let answers = world.records("permission.reviewed")[0]["answers"].clone();
    assert!(answers.to_string().contains("asked_for"), "{answers}");
}
