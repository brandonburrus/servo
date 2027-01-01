use super::*;
use crate::testing::{Owner, World, wish};
use servo_agent_plugin_sdk::protocol::GoalState;
use std::sync::atomic::Ordering;

const MET: &str = "{\"met\": true, \"reason\": \"cargo test passed\"}";
const NOT: &str = "{\"met\": false, \"reason\": \"The changelog is not written\"}";

fn turn(id: &str) -> TurnId {
    TurnId::from(id)
}

#[tokio::test]
async fn a_turn_that_ends_too_early_is_followed_by_another() {
    let world = World::new();
    let track = world.set(wish("all tests pass")).await;
    assert_eq!(
        world.said(),
        ["Goal set. Servo goes on until it is met, for at most $5.00 or 50 turns"]
    );
    world.ends("turn_1", true).await;
    let own = world.session.turns.lock().unwrap()[0].clone();
    assert_eq!((&*own.plugin, &*own.cause), (ID, CAUSE));
    assert!(own.text.contains("all tests pass"), "{}", own.text);
    assert!(track.turn_started(&turn("own_1")));
    let goal = world.goal();
    assert_eq!((goal.started, goal.worked), (1, 2));
    assert_eq!(goal.stands, Stands::Working);
}

#[tokio::test]
async fn the_goal_is_met_when_the_second_model_agrees() {
    let world = World::new();
    let track = world.set(wish("all tests pass")).await;
    world.said();
    world.runs("cargo test", 0, "31 passed");
    world.spend(1_100_000);
    world.judges(MET);
    let says = track.done("The tests pass").await.expect("met");
    assert!(says.contains("is met"), "{says}");
    assert_eq!(
        world.said(),
        ["Goal met in 1 turn, 0s, $1.10. cargo test passed"]
    );
    world.ends("turn_1", false).await;
    assert_eq!(world.turns(), 0, "nothing is left to do");
    assert_eq!(track.stands(), None);
    let again = track.done("x").await.expect_err("it is over");
    assert!(again.contains("has no goal"), "{again}");
}

#[tokio::test]
async fn a_claim_that_is_wrong_says_what_is_missing() {
    let world = World::new();
    let mut wanted = wish("the changelog is written");
    wanted.check = Some("true".to_owned());
    let track = world.set(wanted).await;
    world.said();
    world.judges(NOT);
    let says = track.done("done").await.expect_err("not met");
    assert!(says.contains("The changelog is not written"), "{says}");
    assert_eq!(world.said(), ["Goal not met: The changelog is not written"]);
    let goal = world.goal();
    assert_eq!(goal.missing, "The changelog is not written");
    assert_eq!(goal.checked, Some(true));
    // The third time the owner is asked.
    world.judges(NOT);
    world.judges(NOT);
    let _ = track.done("done").await;
    let says = track.done("done").await.expect_err("not met");
    assert!(says.contains("third time"), "{says}");
    assert_eq!(world.goal().stands, Stands::NeedsInput);
    let news = world.session.news.lock().unwrap().clone();
    assert_eq!(news, [OwnerNews::GoalNeedsYou]);
}

#[tokio::test]
async fn a_failing_check_shows_the_model_what_it_printed() {
    let world = World::new();
    let mut wanted = wish("x");
    wanted.check = Some("echo two are red; exit 2".to_owned());
    let track = world.set(wanted).await;
    let says = track.done("done").await.expect_err("not met");
    assert!(says.contains("printed:\ntwo are red"), "{says}");
    assert_eq!(world.goal().checked, Some(false));
}

#[tokio::test]
async fn the_conversation_hears_how_it_stands_and_only_what_is_news() {
    let world = World::new();
    let mut wanted = wish("x");
    wanted.check = Some("true".to_owned());
    let track = world.set(wanted).await;
    let stood = world.stood();
    let [(true, begun)] = &stood[..] else {
        panic!("told once, with the message: {stood:?}");
    };
    assert_eq!((begun.goal.as_str(), begun.turns), ("x", 1));
    assert_eq!(begun.check.as_deref(), Some("true"));
    assert_eq!((begun.state, begun.checked), (GoalState::Working, None));
    world.judges(NOT);
    let _ = track.done("done").await;
    let stood = world.stood();
    assert_eq!(stood.len(), 1, "{stood:?}");
    assert_eq!(stood[0].1.checked, Some(true));
    track.pause().expect("paused");
    let stood = world.stood();
    assert_eq!(stood.len(), 1, "{stood:?}");
    assert_eq!((stood[0].0, stood[0].1.state), (false, GoalState::Paused));
    // Another one takes its place, and the message of the first says so.
    track.wish(wish("y"));
    track.heard("y", None).await.expect("set");
    let stood = world.stood();
    assert_eq!(stood.len(), 1, "{stood:?}");
    let first = (stood[0].1.goal.as_str(), stood[0].1.state);
    assert_eq!(first, ("x", GoalState::Ended));
    track.say_what_waits();
    let stood = world.stood();
    assert_eq!(stood.len(), 1, "{stood:?}");
    assert_eq!((stood[0].0, stood[0].1.goal.as_str()), (true, "y"));
}

#[tokio::test]
async fn it_is_paused_when_nobody_can_look() {
    let world = World::new();
    let track = world.set(wish("x")).await;
    world.said();
    let failed = Err(servo_agent_plugin_sdk::Error::Other("no key".to_owned()));
    world.session.verdicts.lock().unwrap().push_back(failed);
    track.done("done").await.expect_err("nobody looked");
    let said = world.said();
    assert!(
        said[0].contains("can't be asked: no key. /goal"),
        "{said:?}"
    );
    let says = track.done("done").await.expect_err("paused");
    assert!(says.contains("paused the goal"), "{says}");
}

#[tokio::test]
async fn a_question_waits_for_the_owners_next_message() {
    let world = World::new();
    let track = world.set(wish("x")).await;
    world.said();
    track.blocked("May the export\nbreak?").expect("asked");
    assert_eq!(world.said(), ["Goal needs input: May the export break?"]);
    track.blocked("Again?").expect_err("it waits already");
    world.ends("turn_1", true).await;
    assert_eq!(world.turns(), 0);
    track.turn_started(&turn("turn_2"));
    let told = track.heard("Yes, it may", None).await;
    assert!(
        matches!(&told, Some(Told::Reminder(says)) if says.contains("stays open")),
        "{told:?}"
    );
    assert_eq!(world.goal().stands, Stands::Working);
    assert_eq!(world.goal().turns.len(), 2, "that turn works on it too");
    world.ends("turn_2", true).await;
    assert_eq!(world.turns(), 1);
}

#[tokio::test]
async fn two_turns_that_do_nothing_need_the_owner() {
    let world = World::new();
    let track = world.set(wish("x")).await;
    world.said();
    world.ends("turn_1", false).await;
    for id in ["own_1", "own_2"] {
        assert_eq!(world.goal().stands, Stands::Working);
        track.turn_started(&turn(id));
        world.ends(id, false).await;
    }
    assert_eq!(world.goal().stands, Stands::NeedsInput);
    assert!(world.said()[0].contains("2 turns in a row did nothing"));
    assert_eq!(world.turns(), 2);
}

/// What the model waits for starts the next turn, so Servo starts none.
#[tokio::test(start_paused = true)]
async fn waiting_starts_no_turn_and_one_that_is_called_off_does() {
    let world = World::new();
    world.set(wish("x")).await;
    world.session.busy.store(true, Ordering::SeqCst);
    world.ends("turn_1", true).await;
    assert_eq!(world.goal().stands, Stands::Waiting);
    tokio::time::sleep(LOOK * 20).await;
    assert_eq!(world.turns(), 0);
    world.session.busy.store(false, Ordering::SeqCst);
    tokio::time::sleep(LOOK * 4).await;
    assert_eq!(world.turns(), 1);
    assert_eq!(world.goal().stands, Stands::Working);
    tokio::time::sleep(LOOK * 10).await;
    assert_eq!(world.turns(), 1, "one waits to begin");
}

#[tokio::test]
async fn an_interrupt_and_a_failure_pause_it() {
    for (reason, why) in [
        (TurnReason::Interrupted, "because you interrupted it"),
        (TurnReason::Error, "because its last turn failed"),
        (TurnReason::Stopped, "because its last turn was stopped"),
    ] {
        let world = World::new();
        let track = world.set(wish("x")).await;
        world.said();
        world.ends_as("turn_1", true, reason).await;
        let said = format!("Goal paused, {why}. /goal resume goes on");
        assert_eq!(world.said(), [said]);
        assert_eq!(world.turns(), 0);
        assert_eq!(track.heard("Something else", None).await, None);
        track.resume().await.expect("it goes on");
        assert_eq!(world.said(), ["Goal goes on"]);
        assert_eq!(world.turns(), 1);
        track.resume().await.expect_err("it goes on already");
    }
}

#[tokio::test]
async fn the_owner_is_asked_at_the_limit_of_its_cost() {
    let world = World::new();
    let track = world.set(wish("x")).await;
    world.said();
    world.spend(5_200_000);
    let why = track.may_ask().expect_err("no more requests");
    assert_eq!(why, "The goal has used $5.00, its limit");
    world.owner(Owner::Chooses("Go on with $5.00 more"));
    world.ends_as("turn_1", true, TurnReason::Stopped).await;
    world.until(Stands::Working).await;
    let asked = world.session.questions.lock().unwrap().remove(0);
    assert!(
        asked
            .question
            .starts_with("The goal has used $5.00, its limit\n\nStill missing:")
    );
    assert_eq!(world.said(), ["Goal goes on, for at most $10.20"]);
    assert_eq!(world.turns(), 1);
    track.may_ask().expect("it has more");
}

#[tokio::test]
async fn a_limit_can_be_left_or_end_the_goal() {
    for (does, stands, says) in [
        (
            Owner::Declines,
            Stands::Paused,
            "Goal paused at its limit. /goal resume goes on",
        ),
        (
            Owner::IsAway,
            Stands::Paused,
            "Goal paused at its limit. /goal resume goes on",
        ),
        (
            Owner::Chooses("Leave it paused"),
            Stands::Paused,
            "Goal paused at its limit. /goal resume goes on",
        ),
        (
            Owner::Chooses("End the goal"),
            Stands::Ended,
            "Goal ended. What was done stays",
        ),
    ] {
        let world = World::new();
        let mut wanted = wish("x");
        wanted.most_turns = 1;
        let track = world.set(wanted).await;
        world.said();
        world.ends("turn_1", true).await;
        track.turn_started(&turn("own_1"));
        world.owner(does);
        world.ends("own_1", true).await;
        world.until(stands).await;
        assert_eq!(world.said(), [says], "{does:?}");
        if stands == Stands::Paused {
            // It has nothing left, so the question comes again.
            world.owner(Owner::Chooses("Go on for 1 turn more"));
            track.resume().await.expect("asked");
            world.until(Stands::Working).await;
            assert_eq!(world.said(), ["Goal goes on, for at most 2 turns"]);
        }
    }
}

/// The owner said nothing, and what the session has to say comes when it is opened again.
#[tokio::test]
async fn a_session_that_closes_at_the_limit_does_not_answer_for_the_owner() {
    let world = World::new();
    let mut wanted = wish("x");
    wanted.most_cost = 1;
    let track = world.set(wanted).await;
    world.spend(10);
    world.said();
    world.owner(Owner::Closes);
    world.ends("turn_1", true).await;
    while track.state().question.is_some() {
        tokio::task::yield_now().await;
    }
    assert_eq!(world.goal().stands, Stands::AtLimit);
    assert!(world.said().is_empty());
}

#[tokio::test]
async fn while_the_question_stands_the_goal_can_be_given_up() {
    let world = World::new();
    let mut wanted = wish("x");
    wanted.most_cost = 1;
    let track = world.set(wanted).await;
    world.spend(10);
    world.ends("turn_1", true).await;
    assert_eq!(world.goal().stands, Stands::AtLimit);
    track.resume().await.expect_err("it is asked already");
    assert_eq!(
        track.heard("Hm", None).await,
        None,
        "the question has the answer"
    );
    world.said();
    track.give_up().expect("ended");
    assert_eq!(world.said(), ["Goal ended. What was done stays"]);
    assert!(track.state().question.is_none());
}

#[tokio::test]
async fn the_owner_pauses_resumes_and_ends_it() {
    let world = World::new();
    let track = world.track();
    for nothing in [track.pause(), track.give_up()] {
        assert_eq!(nothing.expect_err("no goal"), NO_GOAL);
    }
    track.resume().await.expect_err("no goal");
    world.set(wish("x")).await;
    world.said();
    assert!(
        !track.pause().expect("paused"),
        "it is the owner's own turn"
    );
    track.pause().expect_err("it is paused");
    world.ends("turn_1", true).await;
    assert_eq!(world.turns(), 0);
    track.resume().await.expect("it goes on");
    track.turn_started(&turn("own_1"));
    assert!(track.give_up().expect("ended"), "its own turn runs");
    assert_eq!(
        world.said(),
        [
            "Goal paused. /goal resume goes on",
            "Goal goes on",
            "Goal ended. What was done stays"
        ]
    );
}

/// It was queued before the owner stopped the goal.
#[tokio::test]
async fn a_turn_for_a_goal_that_stopped_does_not_run() {
    let world = World::new();
    let track = world.set(wish("x")).await;
    world.ends("turn_1", true).await;
    track.pause().expect("paused");
    assert!(!track.turn_started(&turn("own_1")));
    world.said();
    world.ends_as("own_1", false, TurnReason::Stopped).await;
    assert!(world.said().is_empty());
    assert!(track.turn_started(&turn("turn_2")), "the owner's own runs");
}

#[tokio::test]
async fn a_new_goal_takes_the_place_of_the_old() {
    let world = World::new();
    world.set(wish("one")).await;
    world.said();
    world.set(wish("two")).await;
    let said = world.said();
    assert_eq!(said[0], "Goal replaced by the new one");
    assert!(said[1].starts_with("Goal set."));
    assert_eq!(world.goal().text, "two");
}

/// The message that sets a goal is the one with its text, and not one that was sent before.
#[tokio::test]
async fn another_message_sets_no_goal() {
    let world = World::new();
    let track = world.track();
    track.wish(wish("all tests pass"));
    assert_eq!(track.heard("What is this?", None).await, None);
    assert!(track.heard("all tests pass", None).await.is_some());
}

#[tokio::test]
async fn a_longer_message_that_begins_with_the_goal_sets_no_goal() {
    let world = World::new();
    let track = world.track();
    track.wish(wish("fix the login bug"));
    let longer = "fix the login bug on mobile too";
    assert_eq!(track.heard(longer, Some(longer)).await, None);
    assert!(track.open().is_none());
}

#[tokio::test]
async fn the_message_of_the_command_sets_the_goal_with_what_was_added_to_it() {
    let world = World::new();
    let track = world.track();
    track.wish(wish("fix @a.rs"));
    let message = "fix @a.rs\n\n<file>a</file>";
    let told = track.heard(message, Some("/goal  fix @a.rs ")).await;
    assert!(told.is_some());
    assert_eq!(world.goal().text, "fix @a.rs");
}

#[tokio::test]
async fn what_changes_is_said_and_a_new_check_was_not_run() {
    let world = World::new();
    let track = world.set(wish("x")).await;
    world.said();
    track.update(|state| state.goal.as_mut().expect("a goal").checked = Some(true));
    let mut other = wish("y");
    other.check = Some("true".to_owned());
    other.most_turns = 3;
    track.change(other).expect("changed");
    assert_eq!(world.said(), ["Goal changed: y"]);
    let goal = world.goal();
    assert_eq!((goal.checked, goal.most_turns), (None, 3));
}

/// The message that sets the goal says how to end it, so the turns after it don't, until
/// there is another check.
#[tokio::test]
async fn the_model_is_told_once_how_to_end_it() {
    let world = World::new();
    let track = world.set(wish("x")).await;
    let last = || {
        world
            .session
            .turns
            .lock()
            .unwrap()
            .last()
            .expect("a turn")
            .text
            .clone()
    };
    world.ends("turn_1", true).await;
    assert!(last().ends_with("work as before."), "{}", last());

    let mut other = wish("x");
    other.check = Some("cargo test".to_owned());
    track.change(other).expect("changed");
    track.turn_started(&turn("own_1"));
    world.ends("own_1", true).await;
    assert!(
        last().contains("runs the user's check, `cargo test`"),
        "{}",
        last()
    );
    track.turn_started(&turn("own_2"));
    world.ends("own_2", true).await;
    assert!(last().ends_with("work as before."), "{}", last());
}

#[tokio::test]
async fn a_goal_that_changes_while_it_is_looked_at_is_not_met() {
    let world = World::new();
    let track = world.set(wish("x")).await;
    let mut slow = wish("x");
    slow.check = Some("sleep 0.3".to_owned());
    track.change(slow).expect("changed");
    world.judges(MET);
    let claim = track.done("done");
    let change = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        track.change(wish("more")).expect("changed");
    };
    let (says, ()) = tokio::join!(claim, change);
    assert!(says.expect_err("not met").contains("changed the goal"));
    assert_eq!(world.goal().stands, Stands::Working);
}

/// Nobody is there to say that it is to go on.
#[tokio::test]
async fn a_new_process_finds_the_goal_paused() {
    let world = World::new();
    world.set(wish("x")).await;
    world.runs("cargo test", 0, "sk-secret");
    world.ends("turn_1", true).await;
    let world = world.again();
    let goal = world.goal();
    assert_eq!((goal.stands, goal.since_ms), (Stands::Paused, None));
    assert_eq!(goal.evidence.ran[0].output, "[redacted]");
    assert!(world.said().is_empty(), "nobody looks yet");
    world.track().say_what_waits();
    let says = "Goal paused, because the session was closed. /goal resume goes on";
    assert_eq!(world.said(), [says]);
    world.track().resume().await.expect("it goes on");
    assert_eq!(world.turns(), 1);
}

#[tokio::test]
async fn a_goal_that_is_over_stays_over() {
    let world = World::new();
    world.set(wish("x")).await;
    world.track().give_up().expect("ended");
    let world = world.again();
    world.track().say_what_waits();
    assert!(world.said().is_empty());
    assert_eq!(world.goal().stands, Stands::Ended);
}

/// A world whose goal reached its limit of cost, and whose owner answers as `owner`.
async fn at_its_limit(owner: Option<Owner>) -> World {
    let world = World::new();
    let mut wanted = wish("x");
    wanted.most_cost = 1;
    world.set(wanted).await;
    world.spend(10);
    if let Some(owner) = owner {
        world.owner(owner);
    }
    world.ends("turn_1", true).await;
    world
}

/// The goal as a new process finds it, and what it says of it.
fn opened_again(world: World) -> (Stands, Vec<String>) {
    let world = world.again();
    let stands = world.goal().stands;
    world.said();
    world.track().say_what_waits();
    (stands, world.said())
}

#[tokio::test]
async fn a_goal_ended_or_paused_at_its_limit_is_opened_as_it_was_left() {
    for (choice, stands) in [
        ("End the goal", Stands::Ended),
        ("Leave it paused", Stands::Paused),
    ] {
        let world = at_its_limit(Some(Owner::Chooses(choice))).await;
        world.until(stands).await;
        assert_eq!(opened_again(world), (stands, Vec::new()));
    }
}

#[tokio::test]
async fn a_question_at_a_limit_that_was_not_answered_is_opened_paused() {
    let world = at_its_limit(None).await;
    let (stands, said) = opened_again(world);
    assert_eq!(stands, Stands::Paused);
    assert_eq!(said.len(), 1, "{said:?}");
}

#[tokio::test]
async fn a_state_file_with_a_flag_for_the_limit_is_read() {
    for (written, stands) in [
        ("needs_input", Stands::Paused),
        ("ended", Stands::Ended),
        ("paused", Stands::Paused),
    ] {
        let world = World::new();
        world.set(wish("x")).await;
        let file = goal_file(&world);
        let mut kept: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).expect("kept")).expect("json");
        kept["goal"]["stands"] = written.into();
        kept["goal"]["at_limit"] = true.into();
        std::fs::write(&file, kept.to_string()).expect("written");
        assert_eq!(opened_again(world).0, stands, "{written}");
    }
}

fn goal_file(world: &World) -> std::path::PathBuf {
    let home = world.ctx().plugin_dir().expect("a stored session");
    home.join(FILE)
}

#[tokio::test]
async fn a_state_file_that_cannot_be_read_is_moved_aside_and_told_of_once() {
    let world = World::new();
    let file = goal_file(&world);
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("made");
    std::fs::write(&file, "{half").expect("written");
    let aside = file.with_file_name("goal.json.broken");
    std::fs::write(&aside, "earlier").expect("written");

    assert_eq!(world.track().stands(), None);
    world.track();
    let warned = world.warned.lock().unwrap().clone();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(
        warned[0].starts_with("The session's goal couldn't be read: "),
        "{warned:?}"
    );
    world.set(wish("x")).await;
    let second = file.with_file_name("goal.json.1.broken");
    assert_eq!(std::fs::read_to_string(second).expect("moved"), "{half");
    assert_eq!(std::fs::read_to_string(aside).expect("kept"), "earlier");
    assert!(read(&file).expect("read").expect("kept").goal.is_some());
}

#[tokio::test]
async fn a_state_file_that_cannot_be_moved_is_not_written_over() {
    let world = World::new();
    let file = goal_file(&world);
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("made");
    std::fs::write(&file, "{half").expect("written");
    // Every name that it could be moved to is taken.
    std::fs::write(file.with_file_name("goal.json.broken"), "").expect("written");
    for number in 1..100 {
        let taken = file.with_file_name(format!("goal.json.{number}.broken"));
        std::fs::write(taken, "").expect("written");
    }
    world.set(wish("x")).await;
    assert_eq!(std::fs::read_to_string(&file).expect("there"), "{half");
    let warned = world.warned.lock().unwrap().clone();
    assert!(
        warned[1].starts_with("The goal couldn't be written down: "),
        "{warned:?}"
    );
}

#[tokio::test]
async fn a_model_without_a_price_goes_by_turns_alone() {
    let world = World::new();
    world.purse.unknown.store(true, Ordering::SeqCst);
    let track = world.set(wish("x")).await;
    track.said("Did something");
    world.ends("turn_1", true).await;
    assert!(!world.goal().priced);
    world.said();
    world.judges(MET);
    track.done("done").await.expect("met");
    assert!(world.said()[0].starts_with("Goal met in 1 turn, 0s. "));
}

#[tokio::test]
async fn a_session_that_is_over_starts_nothing() {
    let world = World::new();
    world.set(wish("x")).await;
    world.session.over.store(true, Ordering::SeqCst);
    world.ends("turn_1", true).await;
    assert_eq!(world.turns(), 0);
    world.hub.forget(world.ctx().session_id());
    assert!(world.hub.known(world.ctx().session_id()).is_none());
}

#[tokio::test]
async fn a_turn_is_called_what_the_model_said_last() {
    let world = World::new();
    let track = world.set(wish("x")).await;
    track.said("\n## Wrote it\nand more");
    track.said("  \n");
    assert_eq!(world.goal().turns[0].says, "Wrote it");
}

#[tokio::test]
async fn the_goal_is_written_down_only_when_it_changed() {
    let world = World::new();
    let file = goal_file(&world);
    world.track().update(|_| ());
    assert!(!file.exists(), "there never was a goal");

    let track = world.set(wish("x")).await;
    std::fs::remove_file(&file).expect("it was written");
    track.update(|_| ());
    assert!(!file.exists(), "it is as it was");
    track.update(|state| state.goal = None);
    assert!(read(&file).expect("read").expect("kept").goal.is_none());
}

#[tokio::test]
async fn changes_at_the_same_time_keep_the_last_one() {
    let world = World::new();
    let track = world.set(wish("x")).await;
    let started = world.goal().started;
    std::thread::scope(|threads| {
        for _ in 0..4 {
            threads.spawn(|| {
                for _ in 0..50 {
                    track.update(|state| state.goal.as_mut().expect("a goal").started += 1);
                }
            });
        }
    });
    let warned = world.warned.lock().unwrap().clone();
    assert!(warned.is_empty(), "{warned:?}");
    let home = track.ctx.plugin_dir().expect("a stored session");
    let kept = read(&home.join(FILE)).expect("read");
    assert_eq!(
        kept.expect("kept").goal.expect("a goal").started,
        started + 200
    );
}

#[tokio::test]
async fn a_goal_that_cannot_be_kept_is_worked_on_all_the_same() {
    let world = World::new();
    std::fs::write(world.temp.path().join("session"), "no folder").expect("written");
    world.set(wish("x")).await;
    let warned = world.warned.lock().unwrap().clone();
    let written = "The goal couldn't be written down: ";
    assert!(
        warned.iter().any(|one| one.starts_with(written)),
        "{warned:?}"
    );
    assert_eq!(world.goal().stands, Stands::Working);
}

#[tokio::test]
async fn a_turn_that_is_interrupted_before_it_begins_pauses_the_goal() {
    let world = World::new();
    let track = world.set(wish("all tests pass")).await;
    world.ends("turn_1", true).await;
    assert_eq!(world.turns(), 1);
    world.said();
    // The hook for the start of a turn does not hear of one that is stopped that early.
    track
        .turn_ended(&turn("own_1"), TurnReason::Interrupted)
        .await;
    assert_eq!(track.stands(), Some(Stands::Paused));
    track.resume().await.expect("it goes on");
    assert_eq!(world.turns(), 2, "a turn was started for it");
}
