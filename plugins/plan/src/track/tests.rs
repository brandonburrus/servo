use std::sync::atomic::Ordering;

use servo_agent_plugin_sdk::protocol::{PlanState, QuestionReview, ReviewPart, TaskState};
use servo_agent_plugin_sdk::{OwnerNews, TurnId, TurnReason};

use super::*;
use crate::testing::{Owner, World, plan};

fn numbers(numbers: &[&str]) -> Vec<String> {
    numbers.iter().map(|&number| number.to_owned()).collect()
}

fn review(world: &World) -> QuestionReview {
    let questions = world.session.questions.lock().unwrap();
    let page = questions.last().and_then(|asked| asked.page.clone());
    *page.and_then(|page| page.review).expect("a review")
}

#[tokio::test]
async fn a_plan_goes_from_its_start_to_its_last_task() {
    let world = World::new();
    let says = world.starts().await;
    assert!(says.starts_with("Plan mode is on, for plan 1. You can't change the project"));
    assert!(
        says.contains("$SESSION/plan/1, $SESSION/scratch, and target/"),
        "{says}"
    );
    assert!(world.is_held());
    assert_eq!(world.said(), [format!("◇ {}", words::MODE)]);
    world.track().requested(2).await;
    assert_eq!(world.pinned(), ["msg_2"]);

    world
        .proposes(
            &["Add `it`", "Read it"],
            "",
            Owner::Answers("approve", "Keep it.\n"),
        )
        .await;
    assert!(!world.is_held());
    assert_eq!(
        world.session.news.lock().unwrap()[..],
        [OwnerNews::PlanNeedsYou]
    );
    assert_eq!(
        world.said(),
        [
            "◇ Plan Keep sessions  2 tasks",
            "◇ Plan approved with notes Keep sessions  2 tasks\nKeep it."
        ]
    );
    let told = world.only_told();
    assert!(told.starts_turn);
    assert_eq!(told.pin.as_deref(), Some(words::PIN_PLAN));
    assert_eq!(
        told.text,
        "The user approved your plan, with notes. You can change the project now. Their notes:\n\
         > Keep it.\n\
         Where the notes differ from the plan, follow the notes, and use `plan add` and `plan \
         drop` to match.\n\
         Mark each task when it is done, behind the command that proves it: cargo test && plan \
         done 1.1\n\
         Approving the plan allows no command by itself. The permissions are as before.\n\
         This message stays in your context until the plan is completed or canceled.\n\n\
         1. Add `it`\n2. Read it\n\n# Keep sessions\n\nThey are slow.\n\nSo change it."
    );
    assert_eq!(world.answered()[0].notes, "Keep it.");

    let track = world.track();
    let says = track.mark(&numbers(&["1"]), TaskState::Done, None).await;
    assert_eq!(says.unwrap(), "Done: 1. Add `it`. Next: 2. Read it");
    let says = track
        .mark(&numbers(&["2."]), TaskState::Failed, Some("it broke"))
        .await;
    assert_eq!(
        says.unwrap(),
        "Marked as failed: 2. Read it. That was the last task."
    );
    assert_eq!(
        world.said(),
        [
            "✓ Task: Add `it`  1 of 2",
            "✗ Task: Read it  it broke",
            "◇ Plan completed  2 tasks, 1 failed"
        ]
    );
    assert!(track.facts().is_none());
    assert_eq!(world.stood().unwrap().state, PlanState::Completed);

    // It can be taken up again.
    let says = track.mark(&numbers(&["2"]), TaskState::Open, None).await;
    assert_eq!(says.unwrap(), "Open again: 2. Read it. Next: 2. Read it");
    assert_eq!(world.facts().state, PlanState::Working);
}

#[tokio::test]
async fn a_plan_that_is_sent_back_shows_what_changed_since() {
    let world = World::new();
    world.starts().await;
    world
        .proposes(&["One", "Two"], "", Owner::Answers("send_back", "Not two."))
        .await;
    assert!(world.is_held());
    assert_eq!(world.said().last().unwrap(), "◇ Plan sent back\nNot two.");
    let told = world.only_told();
    assert_eq!(
        told.text,
        "The user sent your plan back. You are still in plan mode. Change the plan and propose \
         it again. Their notes:\n> Not two."
    );
    assert_eq!(world.facts().state, PlanState::Planning);

    world
        .proposes(&["One", "Three"], "", Owner::Later("Hm."))
        .await;
    let shown = review(&world);
    let plan = &shown.tabs[0];
    assert_eq!(shown.tabs[1].note, "1 new, 1 removed");
    assert!(
        plan.parts.iter().any(|part| matches!(part,
        ReviewPart::Said { title, text } if title.starts_with("Your notes") && text == "Not two."))
    );
    assert!(shown.notes.is_empty());

    // What was not sent is there again, also with another copy, and an approval counts anew.
    world
        .proposes(&["One", "Four"], "", Owner::Answers("approve", ""))
        .await;
    assert_eq!(review(&world).notes, "Hm.");
    let numbers: Vec<_> = world
        .facts()
        .tasks
        .iter()
        .map(|item| format!("{item:?}"))
        .collect();
    assert_eq!(numbers.len(), 2);
    assert!(numbers[1].contains(r#"number: "2""#), "{numbers:?}");
    assert_eq!(world.facts().total, 2);
}

#[tokio::test]
async fn notes_are_needed_to_send_a_plan_back() {
    let world = World::new();
    world.starts().await;
    world
        .proposes(&["One"], "", Owner::Answers("send_back", " \n"))
        .await;
    assert_eq!(world.facts().state, PlanState::Waiting);
    assert!(world.told().is_empty());
}

#[tokio::test]
async fn a_changed_plan_holds_the_project_until_it_is_answered() {
    let world = World::works_on(&["One", "Two", "Three"]).await;
    let track = world.track();
    track
        .mark(&numbers(&["1"]), TaskState::Done, None)
        .await
        .unwrap();
    assert!(track.propose("").await.unwrap_err().contains("why"));

    world
        .proposes(
            &["One", "Two and a half", "Three"],
            "it differs",
            Owner::Later(""),
        )
        .await;
    assert!(world.is_held());
    let facts = world.facts();
    assert!(facts.changed && facts.state == PlanState::Waiting);
    assert_eq!(
        world.said().last().unwrap(),
        "◇ Changed plan Keep sessions  1 task new, 1 removed"
    );
    let shown = review(&world);
    let labels: Vec<_> = shown
        .answers
        .iter()
        .map(|answer| answer.label.as_str())
        .collect();
    assert_eq!(
        labels,
        ["Approve", "Send back with notes", "Keep the old plan"]
    );

    world.owner(Owner::Answers("keep", "ignored"));
    track.ask().await.unwrap();
    world.settles().await;
    assert!(!world.is_held());
    assert_eq!(world.only_told().text, words::KEPT);
    assert_eq!((world.facts().done, world.facts().total), (1, 3));

    world
        .proposes(
            &["Two and a half", "Three"],
            "it differs",
            Owner::Answers("approve", ""),
        )
        .await;
    let told = world.only_told().text;
    assert!(told.starts_with(
        "The user approved the changed plan. You can change the project again. Finished"
    ));
    assert!(told.contains("1. One (done)\n"), "{told}");
    assert!(
        told.contains("2. Two (dropped: replaced by the changed plan)"),
        "{told}"
    );
    assert!(told.contains("4. Two and a half\n3. Three"), "{told}");
    assert_eq!((world.facts().done, world.facts().total), (1, 3));
}

#[tokio::test]
async fn the_owner_cancels_at_any_time() {
    // Before the model has read of it.
    let world = World::new();
    world.track().start_for_owner(false).await.unwrap();
    world.track().cancel().await.unwrap();
    assert!(!world.is_held());
    assert_eq!(world.hears(), None);
    assert!(world.track().cancel().await.is_err());

    // Before there is a plan, while a turn runs.
    world.starts().await;
    world.track().turn_started(&TurnId::from("turn_1"));
    world.said();
    world.track().cancel().await.unwrap();
    assert_eq!(world.said(), ["◇ Plan mode is off"]);
    let told = world.only_told();
    assert!(told.text == words::CANCELED_EARLY && !told.starts_turn);
    world
        .track()
        .turn_ended(&TurnId::from("turn_1"), TurnReason::Completed);

    // From the review.
    assert!(world.starts().await.contains("for plan 3"));
    world
        .proposes(&["One"], "", Owner::Answers("cancel", "no"))
        .await;
    assert!(!world.is_held());
    assert!(world.told().is_empty());
    assert_eq!(
        world.said().last().unwrap(),
        "◇ Plan canceled Keep sessions"
    );
    assert_eq!(world.hears(), Some(Told::News(words::CANCELED.to_owned())));
    world.track().was_told(words::CANCELED);
    assert_eq!(world.hears(), None);
    assert!(
        world
            .answered()
            .iter()
            .all(|answer| answer.notes.is_empty())
    );
}

#[tokio::test]
async fn the_model_leaves_only_what_it_started_itself() {
    let world = World::new();
    world.starts().await;
    world.said();
    assert_eq!(
        world.track().leave("it is small").await.unwrap(),
        words::LEFT
    );
    assert_eq!(world.said(), ["◇ Plan mode is off: it is small"]);

    world.starts().await;
    world.track().joined();
    world.owner(Owner::Chooses("Keep planning"));
    assert_eq!(
        world.track().leave("it is small.").await.unwrap(),
        words::ASKED
    );
    world.settles().await;
    assert_eq!(
        world.session.questions.lock().unwrap()[0].question,
        "Servo would like to go on without a plan: it is small."
    );
    assert_eq!(world.only_told().text, words::MAY_NOT_LEAVE);
    assert_eq!(
        world.track().leave("please").await.unwrap_err(),
        words::MAY_NOT_LEAVE
    );

    // The next message is another request.
    world.hears();
    world.owner(Owner::Chooses("Leave plan mode"));
    world.track().leave("it is small").await.unwrap();
    world.settles().await;
    assert_eq!(world.only_told().text, words::MAY_LEAVE);
    assert!(!world.is_held() && world.track().facts().is_none());
}

#[tokio::test]
async fn it_goes_by_the_setting() {
    let world = World::new();
    let track = world.track();
    assert!(
        track
            .start_for_model(ModelStarts::Never, "x")
            .await
            .is_err()
    );
    world.owner(Owner::Chooses("Go on without a plan"));
    let says = track
        .start_for_model(ModelStarts::Ask, "it is large.")
        .await;
    assert_eq!(says.unwrap(), words::ASKED);
    world.settles().await;
    assert!(!world.is_held());
    assert_eq!(world.only_told().text, words::NO_PLAN);
    let again = track.start_for_model(ModelStarts::Ask, "it is large").await;
    assert_eq!(again.unwrap_err(), words::NO_PLAN);
    world.hears();
    world.owner(Owner::Chooses("Plan first"));
    track
        .start_for_model(ModelStarts::Ask, "it is large")
        .await
        .unwrap();
    world.settles().await;
    assert!(world.is_held());
    let told = world.only_told();
    assert!(told.starts_turn && told.text.starts_with("Plan mode is on, for plan 1"));
    assert_eq!(told.pin.as_deref(), Some(words::PIN_MODE));
}

#[tokio::test]
async fn it_all_stays_when_the_process_ends() {
    let world = World::new();
    world.starts().await;
    world
        .proposes(&["One"], "", Owner::Later("Think of me"))
        .await;
    let world = world.again();
    assert_eq!(world.facts().state, PlanState::Waiting);
    // It waits also when nobody is there.
    world.owner(Owner::IsAway);
    world.track().ask().await.unwrap();
    world.settles().await;
    world.owner(Owner::Answers("approve", ""));
    world.track().ask().await.unwrap();
    world.settles().await;
    assert_eq!(review(&world).notes, "Think of me");
    // The process ended before the model read the answer.
    let world = world.again();
    let track = world.track();
    track.tell_what_is_owed();
    track.tell_what_is_owed();
    assert!(
        world
            .only_told()
            .text
            .starts_with("The user approved your plan.")
    );
    track.requested(3).await;
    let world = world.again();
    world.track().tell_what_is_owed();
    assert!(world.told().is_empty());
    assert_eq!(world.facts().total, 1);
    assert!(world.warned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_second_plan_sets_the_first_aside() {
    let world = World::works_on(&["One"]).await;
    let track = world.track();
    track.start_for_owner(false).await.unwrap();
    assert!(
        track
            .mark(&numbers(&["1"]), TaskState::Done, None)
            .await
            .is_err()
    );
    track.cancel().await.unwrap();
    assert_eq!(
        (world.facts().id, world.facts().state),
        (1, PlanState::Working)
    );
    track.start_for_owner(false).await.unwrap();
    world
        .proposes(&["Other"], "", Owner::Answers("approve", ""))
        .await;
    assert_eq!(world.facts().id, 3);
    track
        .mark(&numbers(&["1"]), TaskState::Done, None)
        .await
        .unwrap();
    assert!(track.facts().is_none());
}

#[tokio::test]
async fn the_first_plan_stays_pinned_when_the_second_is_canceled() {
    let world = World::works_on(&["One"]).await;
    let track = world.track();
    let pin = |id: &str, says: &str| ContextEdit::pin_for(ID, vec![id.into()], says.to_owned());
    let session = &world.session;
    let first = pin("msg_1", words::PIN_PLAN);
    session.edit_context(first).await.unwrap();
    track.start_for_owner(false).await.unwrap();
    // As the session does when the model reads what plan mode is in the middle of a turn.
    let release = ContextEdit::release_for(ID);
    session.edit_context(release).await.unwrap();
    let second = pin("msg_2", words::PIN_MODE);
    session.edit_context(second).await.unwrap();
    track.cancel().await.unwrap();
    assert_eq!(world.pinned(), ["msg_1"]);
}

#[tokio::test]
async fn an_automation_cannot_end_plan_mode() {
    let world = World::new();
    world.starts().await;
    world.session.unattended.store(true, Ordering::SeqCst);
    let refused = world.track().leave("nobody answers").await.unwrap_err();
    assert_eq!(refused, "nobody is there to ask. End your turn");
    assert!(world.is_held() && world.track().facts().is_some());
}

#[tokio::test]
async fn the_hold_and_the_plan_find_each_other_again() {
    let world = World::new();
    let track = world.track();
    world.starts().await;
    // The session was open without the plugin.
    *world.session.held.lock().unwrap() = None;
    track.agree().await;
    assert!(world.is_held());
    world
        .proposes(&["One"], "", Owner::Answers("approve", ""))
        .await;
    assert!(!world.is_held());
    track.agree().await;
    assert!(!world.is_held());
    // The process ended between the approval and the release.
    let request = crate::track::held_for(1);
    world.session.hold_project(request).await.unwrap();
    track.agree().await;
    assert!(!world.is_held());
}

#[tokio::test]
async fn the_model_is_reminded_of_open_tasks() {
    let world = World::works_on(&["One", "Two"]).await;
    let track = world.track();
    let expected = "Plan: 0 of 2 tasks are done. Next: 1. One";
    assert_eq!(world.hears(), Some(Told::Reminder(expected.to_owned())));

    // Once for each message, and only after some work that ended well.
    world.takes_a_turn(TurnReason::Interrupted);
    world
        .session
        .busy
        .store(true, std::sync::atomic::Ordering::SeqCst);
    world.takes_a_turn(TurnReason::Completed);
    world
        .session
        .busy
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(world.told().is_empty());
    world.takes_a_turn(TurnReason::Completed);
    world.takes_a_turn(TurnReason::Completed);
    let told = world.only_told();
    assert!(told.starts_turn);
    assert!(
        told.text
            .starts_with("You are ending your turn with open tasks: 1. One, 2. Two\n")
    );

    for _ in 0..31 {
        track.requested(4).await;
    }
    let told = world.told();
    assert_eq!(told.len(), 2, "{told:#?}");
    assert!(
        told[0]
            .text
            .contains("none was marked for a while. Next: 1. One\n")
    );

    track.requested(2).await;
    let told = world.only_told();
    assert!(
        told.text.ends_with("Its tasks now:\n1. One\n2. Two"),
        "{}",
        told.text
    );

    track
        .mark(
            &numbers(&["1", "2"]),
            TaskState::Waiting,
            Some("the server"),
        )
        .await
        .unwrap();
    world.hears();
    world.takes_a_turn(TurnReason::Completed);
    assert!(world.told().is_empty());
}

#[tokio::test]
async fn notes_reach_the_model_while_it_works() {
    let world = World::works_on(&["One"]).await;
    let track = world.track();
    track.keep_notes("Keep");
    assert_eq!(track.running().unwrap().notes, "Keep");
    track.send_notes("Keep the export.").await.unwrap();
    assert!(track.running().unwrap().notes.is_empty());
    assert!(world.only_told().text.contains("> Keep the export.\n"));
    assert_eq!(world.answered().last().unwrap().answer, "notes");
    let shown = track.running().unwrap();
    assert_eq!((shown.start, shown.tabs[1].note.as_str()), (1, "0 of 1"));
    track.cancel().await.unwrap();
    assert!(track.send_notes("more").await.is_err());
}

#[tokio::test]
async fn a_text_that_is_too_long_for_the_window_is_only_named() {
    let world = World::new();
    world.session.context.lock().unwrap().limit = Some(1000);
    world.starts().await;
    let long = format!("{}\n{}", plan(&["One"]), "word ".repeat(300));
    world.writes(1, "plan.md", long);
    world.owner(Owner::Answers("approve", ""));
    world.track().propose("").await.unwrap();
    world.settles().await;
    let told = world.only_told().text;
    assert!(told.ends_with(
        "The text of the plan is in $SESSION/plan/1/plan.md. Read it before you go on."
    ));
}

#[tokio::test]
async fn without_a_sandbox_the_model_is_only_asked() {
    let world = World::new();
    world
        .session
        .sandboxed
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let says = world.starts().await;
    assert!(says.contains("Nothing stops you from it here"));
    assert_eq!(
        world.said()[1],
        "◇ Not enforced, because the sandbox is off"
    );
}
