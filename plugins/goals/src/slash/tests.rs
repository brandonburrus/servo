use super::*;
use crate::testing::{Does, Screen, World, wish};
use std::sync::atomic::Ordering;

async fn run(world: &World, screen: &Screen, args: &str) -> String {
    let command = GoalSlash(Arc::clone(&world.hub));
    let ran = command.run(args, screen, world.handle()).await;
    ran.expect("it ran");
    screen.all()
}

#[tokio::test]
async fn a_text_is_the_goal() {
    let world = World::new();
    let screen = Screen::default();
    assert_eq!(run(&world, &screen, " all tests pass ").await, "");
    let sent = screen.sent.lock().unwrap().clone();
    assert_eq!(sent, [("all tests pass".to_owned(), None)]);
    let track = world.track();
    assert!(track.heard("all tests pass", None).await.is_some());
    assert_eq!(world.goal().text, "all tests pass");
}

#[tokio::test]
async fn a_goal_whose_message_is_not_sent_is_not_waited_for() {
    let world = World::new();
    let screen = Screen {
        refuses: true,
        ..Screen::default()
    };
    let said = run(&world, &screen, "all tests pass").await;
    assert!(said.starts_with("The goal was not set: "), "{said}");
    let told = world.track().heard("all tests pass", None).await;
    assert_eq!(told, None);
}

#[tokio::test]
async fn without_a_goal_it_is_filled_in() {
    let world = World::new();
    let screen = Screen::doing([Does::GoesBack]);
    assert_eq!(run(&world, &screen, "").await, "");
    assert!(screen.sent.lock().unwrap().is_empty());
    assert!(screen.done.load(Ordering::SeqCst));
    let screen = Screen::doing([Does::Fills(["x", "true", "1", "2"])]);
    run(&world, &screen, "").await;
    assert_eq!(screen.sent.lock().unwrap()[0].1.as_deref(), Some("/goal x"));
    world.track().heard("x", None).await.expect("set");
    assert_eq!(world.goal().check.as_deref(), Some("true"));
    let plain = Screen {
        plain: true,
        ..Screen::default()
    };
    world.track().give_up().expect("ended");
    let said = run(&World::new(), &plain, "").await;
    assert!(said.contains("/goal <goal>"), "{said}");
}

#[tokio::test]
async fn a_word_pauses_resumes_and_ends_it() {
    let world = World::new();
    for word in ["pause", "resume", "end"] {
        let said = run(&world, &Screen::default(), word).await;
        assert_eq!(said, "This session has no goal. /goal sets one");
    }
    let track = world.set(wish("x")).await;
    world.ends("turn_1", true).await;
    track.turn_started(&servo_agent_plugin_sdk::TurnId::from("own_1"));
    world.said();
    for word in ["pause", "resume", "end"] {
        assert_eq!(run(&world, &Screen::default(), word).await, "");
    }
    assert_eq!(world.said().len(), 3);
    assert_eq!(world.session.interrupted.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn with_a_goal_it_opens_the_page() {
    let world = World::new();
    world.set(wish("x")).await;
    let screen = Screen::default();
    run(&world, &screen, "").await;
    assert!(screen.page().contains("◎ x"));
}

#[tokio::test]
async fn an_agent_has_no_goal() {
    let world = World::at(1, tempfile::tempdir().expect("a folder"));
    let said = run(&world, &Screen::default(), "x").await;
    assert!(said.contains("not for an agent's"), "{said}");
}

#[tokio::test]
async fn only_what_can_be_done_now_is_offered() {
    let world = World::new();
    let command = GoalSlash(Arc::clone(&world.hub));
    let offered = async |typed: &str| {
        let screen = Screen::default();
        let found = command.completions(typed, &screen, world.handle()).await;
        let found = found.into_iter().map(|one| one.value);
        found.collect::<Vec<_>>()
    };
    assert!(offered("").await.is_empty());
    world.set(wish("x")).await;
    assert_eq!(offered("").await, ["pause", "end"]);
    assert_eq!(offered("e").await, ["end"]);
    world.track().pause().expect("paused");
    assert_eq!(offered("").await, ["resume", "end"]);
    assert_eq!(command.subcommands().len(), 3);
    assert!(command.details().contains("second model"));
}
