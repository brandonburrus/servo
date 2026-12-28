use super::*;
use crate::testing::{Does, Screen, World};

async fn asked(does: impl IntoIterator<Item = Does>) -> (Option<Wish>, Vec<PageQuestion>) {
    let world = World::new();
    let screen = Screen::doing(does);
    let page = empty(&screen).await.expect("a page");
    let start = fresh("", Limits::default());
    let wish = ask(&*page, &start, false, true, &world.handle()).await;
    let questions = std::mem::take(&mut *screen.shown.questions.lock().unwrap());
    (wish, questions)
}

#[tokio::test]
async fn a_goal_is_filled_in() {
    let lines = Does::Fills([" all tests pass ", "cargo test", "$2.50", "9"]);
    let (wish, questions) = asked([lines]).await;
    let wish = wish.expect("a goal");
    assert_eq!(wish.text, "all tests pass");
    assert_eq!(wish.check.as_deref(), Some("cargo test"));
    assert_eq!((wish.most_cost, wish.most_turns), (2_500_000, 9));
    let question = &questions[0];
    assert_eq!(question.path, ["Goal"]);
    assert_eq!(question.verb.as_deref(), Some("Start"));
    let form = question.form.as_ref().expect("a form");
    let lines: Vec<_> = form
        .fields
        .iter()
        .map(|field| (&*field.name, &*field.text))
        .collect();
    assert_eq!(
        lines,
        [
            ("Goal", ""),
            ("Check", ""),
            ("Spend at most", "$5.00"),
            ("Turns at most", "50")
        ]
    );
}

#[tokio::test]
async fn a_line_that_is_wrong_is_asked_for_again() {
    for (lines, at, why) in [
        (["", "", "5", "50"], 0, "A goal is needed"),
        (["x", "rm -r a", "5", "50"], 1, "permissions"),
        (["x", "", "much", "50"], 2, "a number above 0"),
        (["x", "", "0", "50"], 2, "a number above 0"),
        (["x", "", "5", "1.5"], 3, "a number above 0"),
    ] {
        let (wish, questions) = asked([Does::Fills(lines), Does::GoesBack]).await;
        assert_eq!(wish, None);
        let again = &questions[1];
        assert!(
            again.error.as_ref().expect("why").contains(why),
            "{lines:?}"
        );
        let form = again.form.as_ref().expect("a form");
        assert_eq!(form.field, at);
        let typed: Vec<_> = form.fields.iter().map(|field| &*field.text).collect();
        assert_eq!(typed, lines, "what was typed stays");
    }
}

#[test]
fn an_amount_keeps_what_counts() {
    assert_eq!(amount(5_000_000), "$5.00");
    assert_eq!(amount(10_200_001), "$10.200001");
}

/// Saving a goal as it was changes nothing in it.
#[test]
fn a_goal_comes_back_as_it_went_in() {
    let mut wish = fresh("x", Limits::default());
    wish.most_cost = 5_123_456;
    assert_eq!(Lines::of(&wish).read(), Ok(wish.clone()));
    assert_eq!(of(&Goal::new(wish.clone(), 0)), wish);
}
