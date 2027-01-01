use servo_agent_plugin_sdk::protocol::TaskState;

use super::*;
use crate::testing::{Owner, Screen, World};
use crate::track::Told;

const FABLE: Owner = Owner::Fills("hand_off", &[("model", "Fable  high")]);

/// Have the owner hand off a plan with one task and a file, on `screen`.
async fn hands_off(screen: &Screen, does: Owner) -> World {
    let world = World::new();
    world.starts().await;
    world.writes(1, "notes/times.md", "It takes 1.4 s");
    world.proposes(&["Add it", "Read it"], "", does).await;
    let track = world.track();
    track.hand_off(screen, &world.handle()).await.unwrap();
    world
}

fn opened(screen: &Screen) -> NewSession {
    match screen.opened.lock().unwrap().remove(0) {
        SwitchTo::New(new) => new,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_new_session_gets_the_plan_and_the_notes() {
    let screen = Screen::default();
    let world = hands_off(&screen, Owner::Answers("hand_off", "Keep the export.")).await;
    let new = opened(&screen);
    assert_eq!(new.handed_off_from, Some("ses_1".into()));
    // The one of the session, since they chose none.
    assert_eq!(new.model.as_deref(), Some("anthropic/opus"));
    assert_eq!(new.cwd, world.handle().cwd());
    assert_eq!(new.worktree, servo_agent_plugin_sdk::WorktreeChoice::Off);
    assert!(new.mode.is_some());
    let first = new.first.unwrap();
    // Only this counts as their words.
    assert_eq!(first.typed, "Keep the export.");
    let starts = "The user approved this plan in another session and handed it to you. You can't \
                  see that session, and the plan was written so that you don't need it. Their \
                  notes:\n> Keep the export.\nWhere the notes differ from the plan, follow the \
                  notes, and use `plan add` and `plan drop` to match.\nIt is plan 1 here. Its \
                  files are in $SESSION/plan/1: notes/times.md. Read those that the plan links to \
                  before you start.\nMark each task when it is done, behind the command that \
                  proves it: cargo test && plan done 1.1\nApproving the plan allows no command by \
                  itself. The permissions decide as always.\nThis message stays in your context \
                  until the plan is completed or canceled.\n\n1. Add it\n2. Read it\n\n# Keep";
    assert!(first.text.starts_with(starts), "{}", first.text);

    let next = world.next();
    assert_eq!(
        next.hears(),
        Some(Told::Reminder(
            "Plan: 0 of 2 tasks are done. Next: 1. Add it".to_owned()
        ))
    );
    let facts = next.facts();
    assert_eq!((facts.id, facts.state), (1, PlanState::Working));
    let file = |name: &str| std::fs::read_to_string(next.session.dir.join("plan/1").join(name));
    assert_eq!(file("notes/times.md").unwrap(), "It takes 1.4 s");
    assert!(file("plan.md").unwrap().contains("Read it"));
    assert!(next.track().running().is_ok());
    next.track().requested(2).await;
    assert_eq!(next.pinned(), ["msg_1"]);
    assert_eq!(
        next.said(),
        ["◇ Plan approved with notes Keep sessions  2 tasks, 1 file"]
    );
    assert_eq!(next.answered()[0].notes, "");
}

#[tokio::test]
async fn the_first_session_works_on_it_no_more() {
    let screen = Screen::default();
    let world = hands_off(&screen, FABLE).await;
    let new = opened(&screen);
    assert_eq!(new.model.as_deref(), Some("anthropic/fable"));
    assert_eq!(new.effort.as_deref(), Some("high"));
    assert!(world.track().facts().is_none() && !world.is_held());
    assert!(world.pinned().is_empty());
    assert_eq!(world.answered().last().unwrap().answer, "hand_off");
    // Nothing starts a turn there.
    assert!(world.told().is_empty());
    let Some(Told::News(says)) = world.hears() else {
        panic!("it is told");
    };
    assert_eq!(says, words::handed_away(1));
    // A second one from the same session gets nothing.
    let mut state = World::next(&world);
    assert!(
        state.track().facts().is_some(),
        "ses_2 is the one that got it"
    );
    state = world.again();
    assert!(state.track().facts().is_none());
}

#[tokio::test]
async fn a_hand_off_that_was_cut_short_is_forgotten() {
    let world = World::new();
    world.starts().await;
    let does = Owner::Answers("hand_off", "");
    world.proposes(&["Add it", "Read it"], "", does).await;
    // The process ended before the new session was open, and the owner approved it here.
    let world = world.again();
    world.owner(Owner::Answers("approve", ""));
    world.track().ask().await.unwrap();
    world.settles().await;
    let one = ["1".to_owned()];
    let track = world.track();
    track.mark(&one, TaskState::Done, None).await.unwrap();
    let next = world.next();
    assert_eq!(next.facts().done, 1, "it goes on where the plan is");
    track.see_if_taken().await;
    assert!(track.facts().is_none());
}

#[tokio::test]
async fn a_plan_is_not_carried_out_twice_when_only_the_new_session_stays() {
    let world = World::new();
    world.starts().await;
    let does = Owner::Answers("hand_off", "");
    world.proposes(&["Add it", "Read it"], "", does).await;
    // The new session took it, and the process ended before the first one knew.
    let next = world.next();
    assert_eq!(next.facts().state, PlanState::Working);
    let world = world.again();
    world.track().see_if_taken().await;
    assert!(world.track().facts().is_none() && !world.is_held());
}

#[tokio::test]
async fn without_a_session_the_plan_waits_and_says_why() {
    let screen = Screen {
        refuses: Some("there is no such model"),
        ..Screen::default()
    };
    let world = hands_off(&screen, Owner::Answers("hand_off", "Keep the export.")).await;
    world.settles().await;
    assert_eq!(world.facts().state, PlanState::Waiting);
    assert!(world.is_held());
    let asked = world.session.questions.lock().unwrap();
    assert_eq!(asked.len(), 2);
    let shown = format!("{:?}", asked[1].page);
    assert!(shown.contains("there is no such model"), "{shown}");
    assert!(shown.contains("Keep the export."), "{shown}");
}

#[tokio::test]
async fn there_has_to_be_something_to_hand_off() {
    let world = World::works_on(&["Add it"]).await;
    let screen = Screen::default();
    tokio::time::pause();
    let track = world.track();
    let said = track.hand_off(&screen, &world.handle()).await;
    assert!(said.unwrap_err().starts_with("There is no plan"));
}

/// The owner typed `/handoff`, of which the plugin hears nothing.
#[tokio::test]
async fn a_plan_that_is_worked_on_goes_along_with_a_handoff() {
    let world = World::new();
    world.starts().await;
    let does = Owner::Answers("approve", "Keep the export.");
    world.proposes(&["Add it", "Read it"], "", does).await;
    let track = world.track();
    track
        .mark(&["1".to_owned()], TaskState::Done, None)
        .await
        .unwrap();
    world.told();
    let next = world.next();
    let Some(Told::News(says)) = next.hears() else {
        panic!("it is told");
    };
    assert!(says.contains("> Keep the export."), "{says}");
    assert!(says.contains("\n1. Add it (done)\n2. Read it\n"), "{says}");
    assert_eq!(next.facts().done, 1);

    track.see_if_taken().await;
    assert!(track.facts().is_none());
    assert_eq!(world.hears(), Some(Told::News(words::handed_away(1))));
    // Another one gets nothing of it, and a resume neither.
    let other = world.next();
    assert!(other.track().facts().is_none());
}

/// A plan that nobody approved is no reason to change anything.
#[tokio::test]
async fn a_plan_that_waits_does_not_go_along() {
    let world = World::new();
    world.starts().await;
    world.proposes(&["Add it"], "", Owner::Later("")).await;
    let next = world.next();
    assert!(next.track().facts().is_none());
    // It is written down, so that a plan which is approved there later is not brought here.
    assert!(next.session.dir.join("plugins/plan/plan.json").exists());
}

#[tokio::test]
async fn the_owner_chooses_the_model() {
    let world = World::new();
    world.starts().await;
    world.proposes(&["Add it"], "", Owner::Later("")).await;
    let session: Arc<dyn SessionOps> = world.session.clone();
    let offer = world.track().hand_offer(&session).await.unwrap();
    let labels: Vec<_> = offer.models.iter().map(|it| it.label.as_str()).collect();
    assert_eq!(labels, ["Opus", "Fable  high", "GPT  high"]);
    let offers = crate::review::Offers {
        goal: None,
        hand: Some(offer),
    };
    let answers = crate::review::answers(false, true, &offers);
    let given = [("model".to_owned(), "GPT  high".to_owned())];
    assert_eq!(
        answers[1].words(true, &given).1,
        "A new session starts with the plan, its files, and your notes, and nothing else. It runs \
         on GPT, high."
    );
    assert_eq!(answers[1].then.as_deref(), Some("/plan hand-off"));
}
