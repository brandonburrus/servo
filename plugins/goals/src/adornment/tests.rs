use super::*;
use crate::testing::{World, wish};
use servo_agent_sdk::{SessionRef, TurnReason};

fn text(line: &Line) -> Option<String> {
    let env = PromptAdornmentEnv::new("/", "m");
    let spans = line.render(&env)?;
    Some(spans.iter().map(|span| span.text.as_str()).collect())
}

#[tokio::test]
async fn it_says_how_the_goal_of_the_session_on_screen_stands() {
    let world = World::new();
    let line = Line::new(Arc::clone(&world.hub));
    assert_eq!(text(&line), None, "nothing is on screen");
    line.shown(&*world.session);
    assert_eq!(text(&line), None, "it has no goal");
    world.set(wish("x")).await;
    assert_eq!(text(&line).as_deref(), Some("Goal: Working"));
    world.ends_as("turn_1", true, TurnReason::Interrupted).await;
    assert_eq!(text(&line).as_deref(), Some("Goal: Paused"));
    world.track().give_up().expect("ended");
    assert_eq!(text(&line), None);
    assert!(line.order() < 0, "before the agents and the jobs");
}

#[tokio::test]
async fn a_session_that_is_opened_again_says_that_its_goal_is_paused() {
    let world = World::new();
    world.set(wish("x")).await;
    let world = world.again();
    let line = Line::new(Arc::clone(&world.hub));
    line.shown(&*world.session);
    line.shown(&*world.session);
    assert_eq!(world.said().len(), 1, "once");
    assert_eq!(text(&line).as_deref(), Some("Goal: Paused"));
}

/// It is said under the message that sets the goal, and that is not in the conversation yet.
#[tokio::test]
async fn that_a_goal_is_set_waits_for_the_message() {
    let world = World::new();
    let track = world.track();
    track.wish(wish("x"));
    track.heard("x").await.expect("it sets the goal");
    let line = Line::new(Arc::clone(&world.hub));
    line.shown(&*world.session);
    assert!(world.said().is_empty());
    track.say_what_waits();
    assert_eq!(world.said().len(), 1);
}

#[test]
fn an_agent_has_no_goal() {
    let world = World::at(1, tempfile::tempdir().expect("a folder"));
    Line::new(Arc::clone(&world.hub)).shown(&*world.session);
    assert!(world.hub.known(&world.session.id()).is_none());
}

#[test]
fn a_state_that_needs_the_owner_stands_out() {
    for (stands, role) in [
        (Stands::Working, Role::Accent),
        (Stands::Waiting, Role::Dim),
        (Stands::NeedsInput, Role::Warn),
        (Stands::Met, Role::User),
    ] {
        assert_eq!(tone(stands), role);
    }
}
