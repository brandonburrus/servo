use super::*;
use crate::testing::wish;

#[test]
fn its_clock_runs_while_it_is_worked_on_or_waited_with() {
    let mut goal = Goal::new(wish("x"), 1_000);
    assert_eq!(goal.took(4_000), 3_000);
    goal.stand(Stands::Waiting, 5_000);
    goal.stand(Stands::Paused, 6_000);
    assert_eq!(goal.took(90_000), 5_000);
    goal.stand(Stands::Working, 100_000);
    assert_eq!(goal.took(101_000), 6_000);
}

#[test]
fn it_ends_at_whichever_limit_comes_first() {
    let mut goal = Goal::new(wish("x"), 0);
    assert_eq!(goal.limit(), None);
    goal.started = 50;
    assert_eq!(goal.limit().as_deref(), Some("50 turns"));
    goal.spent = 5_000_000;
    assert_eq!(goal.limit().as_deref(), Some("$5.00"));
    goal.priced = false;
    goal.started = 0;
    assert_eq!(goal.limit(), None);
}

#[test]
fn it_keeps_the_last_turns_and_commands() {
    let mut goal = Goal::new(wish("x"), 0);
    for at in 0..TURNS + 3 {
        goal.begin_turn(format!("t{at}"));
    }
    assert_eq!((goal.turns.len(), goal.turns[0].id.as_str()), (TURNS, "t3"));
    assert_eq!(goal.worked as usize, TURNS + 3);
    for at in 0..COMMANDS + 2 {
        goal.ran(&format!("c{at}"), "exit code 0");
    }
    let turn = goal.turn().expect("it runs");
    assert_eq!(
        (turn.commands.len(), &*turn.commands[0].0),
        (COMMANDS, "c2")
    );
    turn.over = true;
    assert!(goal.turn().is_none());
}

#[test]
fn it_is_read_back_as_it_was_written() {
    let mut goal = Goal::new(wish("x"), 5);
    goal.begin_turn("t".to_owned());
    goal.evidence.add("ls", "exit code 0".to_owned(), "a");
    let text = serde_json::to_string(&goal).expect("written");
    assert_eq!(serde_json::from_str::<Goal>(&text).expect("read"), goal);
}

#[test]
fn every_state_has_a_name() {
    let all = [
        (Stands::Working, "Working", true, false),
        (Stands::Waiting, "Waiting", true, false),
        (Stands::NeedsInput, "Needs input", false, false),
        (Stands::AtLimit, "Needs input", false, false),
        (Stands::Paused, "Paused", false, false),
        (Stands::Met, "Met", false, true),
        (Stands::Ended, "Ended", false, true),
    ];
    for (stands, name, live, over) in all {
        assert_eq!(
            (stands.name(), stands.is_live(), stands.is_over()),
            (name, live, over)
        );
    }
}
