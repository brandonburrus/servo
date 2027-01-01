use super::*;
use crate::testing::{Does, Screen, World, wish};
use servo_agent_plugin_sdk::TurnId;
use std::sync::atomic::Ordering;

async fn open(world: &World, screen: &Screen) {
    let track = world.track();
    show(&world.hub, &track, screen, &world.handle())
        .await
        .expect("shown");
}

#[tokio::test]
async fn it_shows_the_goal_and_each_turn() {
    let world = World::new();
    let mut wanted = wish("all tests pass");
    wanted.check = Some("cargo test".to_owned());
    let track = world.set(wanted).await;
    world.runs("cargo test", 101, "1 failed");
    track.said("Found the cause");
    world.ends("turn_1", false).await;
    track.turn_started(&TurnId::from("own_1"));
    let screen = Screen::default();
    open(&world, &screen).await;
    let page = screen.page();
    for part in [
        "Goal\nGoal\n◎ all tests pass  Working",
        "\nStill missing: Not looked at yet\n",
        "\nCheck: cargo test\n",
        "\nSpent: $0.00 of $5.00\n",
        "\nTurns: 1 of 50\n",
        "| Still missing: Not looked at yet",
        "| Check: cargo test",
        "| : Servo runs it once",
        "| Spent: $0.00 of $5.00",
        "| Turns: 1 of 50",
        "What happened\n◆ Found the cause  Turn 1",
        "| Run it: exit code 101",
        "◆ Working on it  Turn 2",
        "[Pause, Change, End]",
    ] {
        assert!(page.contains(part), "{part}:\n{page}");
    }
    assert!(screen.done.load(Ordering::SeqCst));
}

#[tokio::test]
async fn the_goal_is_paused_resumed_and_ended_there() {
    let world = World::new();
    let track = world.set(wish("x")).await;
    world.ends("turn_1", true).await;
    track.turn_started(&TurnId::from("own_1"));
    world.said();
    let does = [Does::Act("pause"), Does::Act("resume"), Does::Act("end")];
    let screen = Screen::doing(does);
    open(&world, &screen).await;
    assert_eq!(
        world.said(),
        [
            "Goal paused. /goal resume goes on",
            "Goal goes on",
            "Goal ended. What was done stays"
        ]
    );
    assert_eq!(world.session.interrupted.load(Ordering::SeqCst), 2);
    let again = Screen::doing([Does::Act("pause")]);
    open(&world, &again).await;
    assert!(again.page().ends_with("[New goal]"));
    assert_eq!(
        again.shown.told.lock().unwrap().len(),
        1,
        "why it did nothing"
    );
}

#[tokio::test]
async fn the_goal_is_changed_there() {
    let world = World::new();
    world.set(wish("x")).await;
    world.said();
    let same = Does::Fills(["x", "", "$5.00", "50"]);
    let other = Does::Fills(["y", "", "7", "50"]);
    let does = [Does::Act("change"), same, Does::Act("change"), other];
    let screen = Screen::doing(does);
    open(&world, &screen).await;
    assert_eq!(world.said(), ["Goal changed: y"]);
    assert_eq!(world.goal().most_cost, 7_000_000);
    let questions = screen.shown.questions.lock().unwrap();
    assert_eq!(questions[0].path, ["Goal", "Change"]);
    assert_eq!(questions[0].verb.as_deref(), Some("Save"));
}

#[tokio::test]
async fn a_new_goal_is_set_after_the_old() {
    let world = World::new();
    world.set(wish("x")).await;
    world.track().give_up().expect("ended");
    let lines = Does::Fills(["z", "", "1", "2"]);
    let screen = Screen::doing([Does::Act("new"), lines]);
    open(&world, &screen).await;
    let sent = screen.sent.lock().unwrap().clone();
    assert_eq!(sent, [("z".to_owned(), Some("/goal z".to_owned()))]);
}

#[tokio::test]
async fn a_surface_without_pages_prints_it() {
    let world = World::new();
    world.set(wish("x")).await;
    let screen = Screen {
        plain: true,
        ..Screen::default()
    };
    open(&world, &screen).await;
    let said = screen.all();
    assert!(said.contains("**x**\n\n- State: Working"), "{said}");
    assert!(said.contains("- Turns: 0 of 50"), "{said}");
}

#[test]
fn a_search_finds_what_is_beside_a_row() {
    let beside = Beside(vec![
        vec![PagePart::text("One")],
        vec![PagePart::field("Run", "Cargo test")],
    ]);
    assert_eq!(beside.find("cargo"), [1]);
    assert!(beside.read(7, Sheet::Details).is_empty());
}
