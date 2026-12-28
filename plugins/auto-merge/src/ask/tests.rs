use super::*;
use crate::testing::World;

fn question(key: &str) -> Ask {
    Ask {
        key: key.to_owned(),
        title: "Merge it?".to_owned(),
        text: "All is well".to_owned(),
        warning: Some("It is late".to_owned()),
        shows: Some(("Show the changes".to_owned(), "a.txt".to_owned())),
        choices: vec!["Merge".to_owned(), "Not yet".to_owned()],
    }
}

async fn settle() {
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn an_answer_counts_without_the_choice_that_only_shows() {
    let world = World::new();
    let track = world.track().await;
    for (says, means) in [
        (Some("Merge"), Answer::Chose(0)),
        (Some("Not yet"), Answer::Chose(1)),
        (Some("Something else"), Answer::Declined),
        (None, Answer::Declined),
        (Some("nobody"), Answer::Nobody),
    ] {
        world.answer(Some("Show the changes"));
        world.answer(says);
        assert_eq!(track.put(question("a")).await, means);
    }
    let last = world.questions().pop().expect("one");
    assert_eq!(last.question, "All is well\n\na.txt");
    assert_eq!(last.look.warning.as_deref(), Some("It is late"));
    assert!(last.look.only_choices, "nothing can be typed");
    let bare = Ask {
        shows: None,
        ..question("a")
    };
    world.answer(Some("Not yet"));
    assert_eq!(track.put(bare).await, Answer::Chose(1));
}

#[tokio::test]
async fn one_question_is_up_at_a_time_and_an_old_one_is_taken_back() {
    let world = World::new();
    let track = world.track().await;
    assert_eq!(track.ask(312, question("a")), None);
    settle().await;
    assert_eq!(track.ask(315, question("b")), None, "it waits for its turn");
    settle().await;
    assert_eq!(world.questions().len(), 1);
    // What it is about has changed, so the first is of no use any more.
    let old = track
        .state()
        .question
        .as_ref()
        .map(|up| up.task.clone())
        .expect("one is up");
    assert_eq!(track.ask(312, question("c")), None);
    settle().await;
    assert!(old.is_finished());
    assert_eq!(world.questions().len(), 2);
    // A look that does not come to it keeps it, and one that asks nothing drops it.
    track.state().question.as_mut().expect("one").current = false;
    track.keep_question(312);
    track.drop_old_question();
    assert!(track.state().question.is_some());
    track.state().question.as_mut().expect("one").current = false;
    track.drop_old_question();
    assert!(track.state().question.is_none());
}
