//! `/cost` over a real session: what it adds up, and where its rows lead.

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{after, asks, says, to};

use super::diff::wide;
use super::*;

const DOWN: &str = "\u{1b}[B";
const ENTER: &str = "\r";
const ESC: &str = "\u{1b}";
const TAB: &str = "\t";

/// A workspace whose model costs ten dollars for a million tokens, with `more` in its config.
pub(super) fn priced(more: &Value) -> Workspace {
    let workspace = Workspace::new();
    let mut config = json!({
        "sandbox": {"mode": "none"},
        // Reviews would add to each sum.
        "permissions": {"mode": "all"},
        "providers": {"mock": {"models": {"scenario": {
            "pricing": {"input_per_mtok": 10, "output_per_mtok": 10},
        }}}},
    });
    let more = more.as_object().expect("an object").clone();
    config.as_object_mut().expect("an object").extend(more);
    workspace.configure(&config);
    workspace
}

/// `reply`, for which `tokens` went in.
pub(super) fn uses(tokens: u64, reply: Reply) -> Reply {
    Reply {
        usage: Some(json!({"prompt_tokens": tokens, "completion_tokens": 0})),
        ..reply
    }
}

#[test]
fn it_adds_up_the_session_and_its_agents_and_leads_to_their_steps() {
    let workspace = priced(&json!({"budgeting": {"limits": {"cost": 5}}}));
    let mock = Mock::start(vec![
        to(
            "lead the work",
            uses(100_000, asks("ask --name digger 'dig here'")),
        ),
        to("dig here", uses(50_000, says("a bone"))),
        to("lead the work", uses(20_000, says("the work is done"))),
        to("say goodbye", uses(5_000, says("so long"))),
    ]);
    let mut surface = wide(&workspace, &mock);
    surface.type_at("lead the work\r");
    surface.wait_for("the work is done");
    surface.wait_until_idle();
    surface.type_at("say goodbye\r");
    surface.wait_for("so long");
    surface.wait_until_idle();
    // Each turn closes with its own, and the title line has all of it.
    surface.wait_for_row("Completed in", &["$1.70"]);
    surface.wait_for("$0.05");
    surface.wait_for_row("project", &["$1.75"]);

    surface.type_at("/cost\r");
    surface.wait_for("Cost \u{b7} $1.75 of $5.00");
    surface.wait_for_row("\u{25cf} This session only", &["$1.25"]);
    surface.wait_for_row("\u{25c7} digger", &["$0.5000"]);
    surface.wait_for("$1.75 of $5.00");

    surface.type_at(TAB);
    surface.wait_for_row("\u{25c6} lead the work", &["$1.70"]);
    surface.wait_for_row("\u{25c6} say goodbye", &["$0.0500"]);
    surface.type_at(DOWN);
    surface.wait_for("Who worked on it");
    surface.type_at(TAB);
    surface.wait_for_row("mock/scenario", &["$1.75"]);

    // The steps of the agent, with what each cost, and back to where it was asked from.
    surface.type_at(TAB);
    surface.wait_for("By agent");
    surface.type_at(DOWN);
    surface.type_at(DOWN);
    surface.wait_for_mark("\u{25c7} digger");
    surface.type_at(ENTER);
    surface.wait_for("Inspect \u{203a} Agent digger");
    surface.wait_for_row("\u{25cf} a bone", &["50.0k", "$0.50"]);
    surface.type_at(ESC);
    surface.wait_for("Enter opens everything it did");
    surface.type_at(ESC);
    surface.wait_for("Cost \u{b7} $1.75 of $5.00");
    surface.type_at(ESC);
    surface.wait_for(SETTLED);
    assert_eq!(mock.received(), 4, "it asks no model");
    leave_from(&mut surface, 0);
}

#[test]
fn it_follows_a_turn_and_gives_no_total_once_a_model_has_no_price() {
    let workspace = priced(&json!({}));
    let mock = Mock::start(vec![
        uses(
            100_000,
            asks("until test -e go; do sleep 0.05; done; ask --model mock/other 'dig here'"),
        ),
        to("dig here", uses(50_000, says("a bone"))),
        after(2, uses(20_000, says("the work is done"))),
    ]);
    let mut surface = wide(&workspace, &mock);
    surface.type_at("lead the work\r");
    surface.wait_for("Executing");
    surface.type_at("/cost\r");
    surface.wait_for("Cost \u{b7} $1.00 \u{b7} still running");
    workspace.write("go", "");
    surface.wait_for("Cost \u{b7} Unknown");
    surface.wait_for("mock/other has no known price, so there is no total.");
    surface.wait_for("https://getservo.dev/reference/configuration/models/#pricing");
    surface.wait_for_row("\u{25cf} This session only", &["$1.20"]);
    surface.wait_until_gone("still running");
}

#[test]
fn it_says_what_it_needs_with_nothing_that_keeps_count() {
    let workspace = priced(&json!({"budgeting": {"disabled": true}}));
    let mock = Mock::start(vec![]);
    let mut surface = wide(&workspace, &mock);
    surface.type_at("/cost\r");
    surface.wait_for("/cost needs the budgeting plugin, which is off.");
}
