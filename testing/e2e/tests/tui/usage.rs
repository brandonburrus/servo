//! `/usage` over real sessions: this one, all of them, and the way to `/cost`.

use serde_json::json;
use servo_agent_e2e::common::agents::says;

use super::cost::{priced, uses};
use super::diff::wide;
use super::*;

const DOWN: &str = "\u{1b}[B";
const ENTER: &str = "\r";
const ESC: &str = "\u{1b}";
const TAB: &str = "\t";

#[test]
fn it_adds_up_this_session_and_every_other_and_leads_to_cost() {
    let workspace = priced(&json!({}));
    let mock = Mock::start(vec![
        to("the first", uses(100_000, says("one is done"))),
        to("the second", uses(20_000, says("two is done"))),
    ]);
    let mut surface = wide(&workspace, &mock);
    surface.type_at("the first\r");
    surface.wait_for("one is done");
    surface.wait_until_idle();
    surface.type_at("/new\r");
    surface.wait_until_ready();
    surface.type_at("the second\r");
    surface.wait_for("two is done");
    surface.wait_until_idle();

    surface.type_at("/usage\r");
    surface.wait_for("Usage \u{b7} $0.2000");
    surface.wait_for_row("mock/scenario", &["20.0k", "$0.2000"]);
    surface.type_at(TAB);
    surface.wait_for("2 sessions, agents included");
    surface.wait_for("Usage \u{b7} $1.20");
    surface.type_at(TAB);
    surface.wait_for("Usage \u{203a} All sessions");
    surface.wait_for("Usage \u{b7} $1.20");
    surface.wait_for("Last 30 days");

    // Into the model, which has the one day, and back.
    surface.type_at(DOWN);
    surface.type_at(ENTER);
    surface.wait_for("All sessions \u{203a} mock/scenario");
    surface.type_at(ESC);
    surface.wait_for("This project");
    surface.type_at(TAB);
    surface.wait_for("Usage \u{b7} $0.2000");
    surface.type_at(DOWN);
    surface.type_at(ENTER);
    surface.wait_for("Cost \u{203a} By model \u{203a} mock/scenario");
    surface.type_at(ESC);
    surface.wait_for(SETTLED);

    surface.type_at("/usage --since 2020-01-01\r");
    surface.wait_for("Since Jan 1, 2020");
    surface.wait_for("Usage \u{b7} $1.20");
    surface.type_at(ESC);
    surface.wait_for(SETTLED);
    surface.type_at("/usage yesterday\r");
    surface.wait_for("/usage takes only --since and a day");
    assert_eq!(mock.received(), 2, "it asks no model");
}
