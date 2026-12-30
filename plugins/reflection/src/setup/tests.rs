use std::sync::atomic::Ordering;

use servo_agent_sdk::ModelPick;

use super::*;
use crate::testing::{Does, Screen, World, lines, settings};

async fn sets(world: &World, screen: &Screen) {
    run(&world.reflection, screen, &world.handle())
        .await
        .unwrap();
}

fn saved(screen: &Screen) -> Vec<(String, Option<String>)> {
    screen.set.keys.lock().unwrap().clone()
}

fn one(key: &str, value: Option<&str>) -> (String, Option<String>) {
    let key = format!("experimental.reflection.{key}");
    (key, value.map(str::to_owned))
}

#[tokio::test]
async fn each_setting_is_saved_when_it_is_chosen() {
    let world = World::new();
    let screen = Screen::doing([
        Does::Act(CHANGE, "auto"),
        Does::Picks(1),
        Does::Act(CHANGE, "every_minutes"),
        Does::Picks(2),
        Does::Act(CHANGE, "idle_hours"),
        Does::Picks(2),
        Does::Act(CHANGE, "day_cost"),
        Does::Picks(3),
        Does::Back,
    ]);
    sets(&world, &screen).await;
    assert_eq!(
        saved(&screen),
        [
            one("auto", Some("false")),
            one("every_minutes", Some("120")),
            one("idle_hours", Some("24")),
            one("day_cost", Some("5")),
        ]
    );
    assert_eq!(
        screen.page(),
        "- Reflection: Off\n- Model: Automatic\n- How often it looks: Every 2 hours\n\
         - Reads a session after: 1 day without activity\n- Most it costs a day: $5.00"
    );
    assert_eq!(
        screen.told()[0],
        "Saved for all your projects, and used here when this turn ends"
    );
}

#[tokio::test]
async fn the_same_or_nothing_saves_nothing() {
    let world = World::new();
    let screen = Screen::doing([
        Does::Act(CHANGE, "auto"),
        Does::Picks(0),
        Does::Act(CHANGE, "idle_hours"),
        Does::Back,
        Does::Act(CHANGE, "day_cost"),
        Does::Picks(4),
        Does::Back,
        Does::Act(CHANGE, "model"),
        Does::Picks(1),
        Does::Back,
    ]);
    sets(&world, &screen).await;
    assert!(saved(&screen).is_empty() && screen.told().is_empty());
}

#[tokio::test]
async fn another_amount_is_typed_and_checked() {
    let world = World::new();
    let screen = Screen::doing([
        Does::Act(CHANGE, "day_cost"),
        Does::Picks(4),
        Does::Types("a lot"),
        Does::Types(" $0.75 "),
        Does::Back,
    ]);
    sets(&world, &screen).await;
    assert_eq!(saved(&screen), [one("day_cost", Some("0.75"))]);
    let questions = screen.shown.questions.lock().unwrap();
    assert!(questions[2].error.is_some());
    assert_eq!(
        questions[2].path,
        ["Reflection", "Setup", "Most it costs a day"]
    );
}

#[tokio::test]
async fn a_model_is_chosen_from_all_of_them_and_taken_back() {
    let mut now = settings();
    now.model = Some("mine/reader".to_owned());
    let world = World::with(now);
    let screen = Screen::doing([
        Does::Act(CHANGE, "model"),
        Does::Picks(2),
        Does::Act(CHANGE, "model"),
        Does::Picks(0),
        Does::Back,
    ]);
    *screen.picks.lock().unwrap() = Some(ModelPick::new("mine/other"));
    sets(&world, &screen).await;
    assert_eq!(
        saved(&screen),
        [one("model", Some("mine/other")), one("model", None)]
    );
    let questions = screen.shown.questions.lock().unwrap();
    assert_eq!((questions[0].start, questions[0].choices.len()), (1, 3));
}

#[tokio::test]
async fn a_model_that_could_not_be_used_is_refused() {
    for (pick, priced, why) in [
        ("mine/other", false, "The price of other is not known"),
        ("gone/other", true, "no provider is called gone"),
    ] {
        let world = World::new();
        if !priced {
            *world.session.reader.price.lock().unwrap() = None;
        }
        let does = [Does::Act(CHANGE, "model"), Does::Picks(1), Does::Back];
        let screen = Screen::doing(does);
        *screen.picks.lock().unwrap() = Some(ModelPick::new(pick));
        sets(&world, &screen).await;
        assert!(saved(&screen).is_empty());
        assert!(screen.told()[0].contains(why), "{:?}", screen.told());
    }
}

#[tokio::test]
async fn what_could_not_be_saved_or_used_is_said() {
    let world = World::new();
    let does = || [Does::Act(CHANGE, "auto"), Does::Picks(1), Does::Back];
    let screen = Screen::doing(does());
    screen.set.refuses.store(true, Ordering::SeqCst);
    sets(&world, &screen).await;
    assert!(screen.told()[0].ends_with("the disk is full"));
    assert!(screen.page().starts_with("- Reflection: On"));

    world.session.busy.store(false, Ordering::SeqCst);
    let screen = Screen::doing(does());
    sets(&world, &screen).await;
    assert!(screen.told()[0].starts_with("Saved, but this session goes on without it"));
}

#[tokio::test]
async fn without_pages_the_settings_are_printed_with_their_keys() {
    let world = World::new();
    let screen = Screen {
        plain: true,
        ..Screen::default()
    };
    sets(&world, &screen).await;
    let said = screen.said.lock().unwrap().join("\n");
    assert!(
        said.contains("Model: Automatic, `experimental.reflection.model`"),
        "{said}"
    );
}

#[test]
fn a_value_that_was_written_by_hand_can_be_kept() {
    let mut now = settings();
    now.every = Duration::from_secs(45 * 60);
    now.idle = Duration::from_secs(48 * HOUR);
    let (choices, start) = Knob::Every.choices(&now);
    let labels: Vec<_> = choices.iter().map(|(it, _)| it.label.as_str()).collect();
    assert_eq!(start, 2);
    assert_eq!(
        labels,
        [
            "Every 15 minutes",
            "Every 30 minutes",
            "Every 45 minutes",
            "Every 2 hours",
            "Once a day"
        ]
    );
    assert_eq!(Knob::Idle.says(&now), "2 days without activity");
    now.every = Duration::from_secs(60);
    assert_eq!(Knob::Every.says(&now), "Every minute");
}

#[test]
fn each_row_says_what_it_means_and_is_found_by_it() {
    let knobs = Knobs(settings());
    for row in 0..Knob::ALL.len() {
        assert_eq!(lines(knobs.read(row, Sheet::Details)).len(), 3);
    }
    assert!(knobs.read(9, Sheet::Details).is_empty());
    assert_eq!(knobs.find("provider"), [1]);
    assert_eq!(knobs.find("$1.00"), [4]);
}
