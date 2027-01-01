use serde_json::json;
use servo_agent_plugin_sdk::{EndReason, SessionInfo, Sha256Hex};

use super::*;
use crate::suggest::Does;
use crate::testing::at_once;
use crate::testing::{HOUR, World, settings, typed};

fn nothing(world: &World, times: usize) {
    for _ in 0..times {
        world.says(&json!({ "lessons": [] }));
    }
}

fn read(world: &World) -> Vec<String> {
    std::mem::take(&mut *world.session.past.read.lock().unwrap())
}

fn work() -> Vec<servo_agent_plugin_sdk::PastPart> {
    vec![typed(1, "do it")]
}

#[tokio::test]
async fn suggestions_are_told_of_once() {
    let world = crate::suggest::tests::world("");
    assert!(!world.reflection.has_news().await);
    let add = |text: &str| {
        let does = Does::Line {
            line: text.to_owned(),
            folder: None,
            instead_of: None,
        };
        let from = crate::kept::Shown::Said(Vec::new());
        let one = crate::suggest::new("one", 0, does, &from);
        let project = &world.reflection.project;
        let kept = &world.reflection.kept;
        at_once(kept.change_suggestions(project, |there| there.push(one))).unwrap();
    };
    add("Use pnpm");
    let off = world.set(settings());
    assert!(!off.has_news().await, "that kind is off");
    assert!(world.reflection.has_news().await);
    assert!(!world.reflection.has_news().await);
    add("Be kind");
    assert!(world.reflection.has_news().await);
}

#[tokio::test]
async fn a_round_reads_the_newest_three_that_have_rested() {
    let world = World::new();
    nothing(&world, 9);
    world.had("busy", HOUR, work());
    for (id, hours) in [("a", 4), ("b", 5), ("c", 6), ("d", 7)] {
        world.had(id, hours * HOUR, work());
    }
    world.had("old", 15 * 24 * HOUR, work());
    assert_eq!(world.round().await, None);
    assert_eq!(read(&world), ["a", "b", "c"]);
    assert_eq!(world.round().await, None);
    assert_eq!(read(&world), ["d"]);
    assert_eq!(world.round().await, None);
    assert!(read(&world).is_empty());

    // It went on, and has rested again.
    let more = vec![typed(1, "do it"), typed(2, "and this")];
    world.had("d", 3 * HOUR + 60, more);
    assert_eq!(world.round().await, None);
    assert_eq!(read(&world), ["d"]);
    assert_eq!(world.asked().len(), 5);
}

#[tokio::test]
async fn one_that_fails_does_not_stand_in_the_way() {
    let world = World::new();
    world.had("a", 4 * HOUR, work());
    world.had("b", 5 * HOUR, work());
    let damaged = world.session.past.texts.lock().unwrap().remove("a");
    assert!(damaged.is_some());
    nothing(&world, 1);
    let held = world.round().await.unwrap();
    assert!(held.contains("its log is damaged"), "{held}");
    assert_eq!(read(&world), ["a", "b"]);
    assert_eq!(world.round().await, None);
    assert!(read(&world).is_empty());
}

#[tokio::test]
async fn what_holds_it_up_is_said_with_the_way_out() {
    let world = World::new();
    world.had("a", 4 * HOUR, work());
    world.reflection.kept.spend(1_000_000, 0).unwrap();
    let held = world.round().await.unwrap();
    assert!(
        held.contains("daily limit") && held.contains("/reflect setup"),
        "{held}"
    );
    let world = World::new();
    world.had("a", 4 * HOUR, work());
    *world.session.reader.price.lock().unwrap() = None;
    let held = world.round().await.unwrap();
    assert!(held.contains("price of anthropic/small") && held.contains("/reflect setup"));
}

#[tokio::test]
async fn an_answer_of_no_use_is_asked_for_three_times() {
    let world = World::new();
    world.had("a", 4 * HOUR, work());
    for _ in 0..5 {
        world.says(&json!({ "nothing": 1 }));
        world.round().await;
    }
    assert_eq!(read(&world).len(), 3);
}

#[tokio::test]
async fn another_process_that_reads_is_left_to_it() {
    let world = World::new();
    world.had("a", 4 * HOUR, work());
    let held = world.reflection.kept.lock().unwrap();
    assert_eq!(world.round().await, None);
    assert!(read(&world).is_empty());
    drop(held);
    nothing(&world, 1);
    world.round().await;
    assert_eq!(read(&world), ["a"]);
}

fn info() -> SessionInfo {
    let text = String::new;
    SessionInfo::new(
        "ses_now".into(),
        text(),
        text(),
        text(),
        text(),
        text(),
        text(),
        Sha256Hex::new(""),
        None,
    )
}

async fn starts(rounds: &Rounds, world: &World) {
    starts_with(rounds, &world.ctx()).await;
}

async fn starts_with(rounds: &Rounds, ctx: &SessionCtx) {
    let start = SessionStartHook::call(rounds, SessionStartInput::new(info()), ctx);
    assert!(matches!(start.await, Ok(SessionStartAnswer::Continue)));
}

async fn ends(rounds: &Rounds, world: &World) {
    let input = SessionEndInput::new(info(), EndReason::Completed);
    let ctx = world.ctx();
    let end = SessionEndHook::call(rounds, input, &ctx);
    assert!(matches!(end.await, Ok(SessionEndAnswer::Continue)));
}

/// Wait in time that does not pass by itself, and let what is due run.
async fn passes(time: Duration) {
    tokio::time::sleep(time).await;
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn rounds_start_a_minute_after_the_first_message_and_end_with_the_session() {
    let world = World::new();
    nothing(&world, 9);
    world.had("a", 4 * HOUR, work());
    let rounds = Rounds(Arc::clone(&world.reflection));
    starts(&rounds, &world).await;
    starts(&rounds, &world).await;
    passes(FIRST / 2).await;
    assert!(read(&world).is_empty());
    passes(FIRST).await;
    assert_eq!(read(&world), ["a"]);

    ends(&rounds, &world).await;
    passes(FIRST * 2).await;
    assert!(world.reflection.hub.lock().timed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_session_that_is_left_and_opened_again_at_once_has_rounds() {
    let world = World::new();
    nothing(&world, 9);
    world.had("a", 4 * HOUR, work());
    let rounds = Rounds(Arc::clone(&world.reflection));
    starts(&rounds, &world).await;
    passes(FIRST / 2).await;

    ends(&rounds, &world).await;
    // What is left of the first time still waits for its minute to pass.
    starts_with(&rounds, &world.reopened()).await;
    passes(FIRST * 2).await;
    assert_eq!(read(&world), ["a"]);
}

#[tokio::test(start_paused = true)]
async fn a_change_to_how_often_counts_at_once() {
    let mut rare = settings();
    rare.every = Duration::from_secs(24 * 60 * 60);
    let world = World::with(rare);
    nothing(&world, 9);
    let kept = &world.reflection.kept;
    kept.look(&world.reflection.project).unwrap();
    world.had("a", 4 * HOUR, work());
    let rounds = Rounds(Arc::clone(&world.reflection));
    starts(&rounds, &world).await;
    passes(FIRST * 60).await;
    assert!(read(&world).is_empty());

    let mut often = settings();
    often.every = Duration::ZERO;
    ends(&rounds, &world).await;
    starts(&Rounds(world.set(often)), &world).await;
    passes(FIRST * 2).await;
    assert_eq!(read(&world), ["a"]);
}

#[tokio::test(start_paused = true)]
async fn only_a_session_of_a_person_has_rounds() {
    let world = World::new();
    world.had("a", 4 * HOUR, work());
    let rounds = Rounds(Arc::clone(&world.reflection));
    for origin in [
        WorkOrigin::Agent,
        WorkOrigin::Nested,
        WorkOrigin::Automation,
    ] {
        *world.session.origin.lock().unwrap() = origin;
        starts(&rounds, &world).await;
    }
    world.end();
    starts(&rounds, &world).await;
    assert!(world.reflection.hub.lock().timed.is_empty());
}
