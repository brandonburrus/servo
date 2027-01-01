use servo_agent_plugin_sdk::Moment;

use super::*;

/// An opening that was given up leaves the host following the agent, and what it said of it
/// then can still be on its way when the next answer has been taken.
#[test]
fn what_was_said_of_an_agent_before_the_answer_is_not_added_after_it() {
    let agents = Agents::default();
    agents.follow("3", 10, Moment::default());

    agents.take("3", 9, Told::Closed);
    assert!(agents.open().contains_key("3"));

    agents.take("3", 10, Told::Closed);
    assert!(!agents.open().contains_key("3"));
}
