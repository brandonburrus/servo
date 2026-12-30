use crossterm::event::{KeyCode, KeyModifiers};

use super::*;

fn press(leaving: &mut Leaving, code: KeyCode) -> Answer {
    leaving.key(Keymap::standard(), &KeyEvent::new(code, KeyModifiers::NONE))
}

/// The question once it has been drawn whole and has stood for a moment.
fn drawn(going: Going) -> Leaving {
    let mut leaving = Leaving::new(going);
    leaving.shown.set(2);
    leaving.stand();
    leaving
}

const TURN: Going = Going {
    turns: 1,
    commands: 0,
    agents: 0,
    jobs: 0,
    workflows: 0,
};

#[test]
fn the_question_names_what_is_going_and_nothing_else() {
    let said = |turns, commands, agents, jobs| {
        Going {
            turns,
            commands,
            agents,
            jobs,
            workflows: 0,
        }
        .said()
    };
    assert_eq!(said(1, 0, 2, 1), "Still running: 1 turn, 2 agents, 1 job");
    assert_eq!(said(1, 0, 0, 0), "Still running: 1 turn");
    assert_eq!(said(0, 0, 1, 0), "Still running: 1 agent");
    assert_eq!(said(0, 0, 0, 3), "Still running: 3 jobs");
    assert_eq!(said(1, 0, 0, 2), "Still running: 1 turn, 2 jobs");
    assert_eq!(said(0, 0, 4, 1), "Still running: 4 agents, 1 job");
    assert_eq!(said(0, 1, 0, 0), "Still running: 1 command");
    assert!(TURN.any());
    assert!(!Going::default().any(), "nothing is not worth asking about");
}

#[test]
fn enter_takes_the_row_and_the_first_one_stops() {
    let mut leaving = drawn(TURN);
    assert_eq!(press(&mut leaving, KeyCode::Enter), Answer::Stop);
    for down in [KeyCode::Down, KeyCode::Char('j'), KeyCode::Up] {
        let mut leaving = drawn(TURN);
        assert_eq!(press(&mut leaving, down), Answer::Stay);
        assert_eq!(press(&mut leaving, KeyCode::Enter), Answer::Cancel);
    }
}

/// A session that can go on is left running by the row that is picked already.
#[test]
fn a_session_that_can_go_on_is_left_running_first() {
    let drawn = || {
        let mut leaving = Leaving::new(TURN).or_detach(None);
        leaving.shown.set(3);
        leaving.stand();
        leaving
    };
    assert_eq!(
        drawn().question.choices,
        [
            "Detach   keep working, come back with servo session resume",
            "Stop     end everything and quit",
            "Cancel",
        ]
    );
    let answers = [Answer::Detach, Answer::Stop, Answer::Cancel];
    for (steps, answer) in answers.into_iter().chain([Answer::Detach]).enumerate() {
        let mut leaving = drawn();
        for _ in 0..steps {
            assert_eq!(press(&mut leaving, KeyCode::Down), Answer::Stay);
        }
        assert_eq!(press(&mut leaving, KeyCode::Enter), answer, "{steps} down");
    }
    let mut up = drawn();
    press(&mut up, KeyCode::Up);
    assert_eq!(press(&mut up, KeyCode::Enter), Answer::Cancel);
    let mut wheel = drawn();
    assert!(!wheel.wheel(false));
    assert!(wheel.wheel(true) && wheel.wheel(true) && !wheel.wheel(true));
    assert_eq!(press(&mut wheel, KeyCode::Enter), Answer::Cancel);

    // The Enter that sent `/quit`, still held down.
    let mut held = Leaving::new(TURN).or_detach(None);
    held.shown.set(3);
    assert_eq!(press(&mut held, KeyCode::Enter), Answer::Stay);
}

#[test]
fn a_session_of_another_machine_says_how_to_come_back_to_it() {
    let mini = Machine::new("mini");
    let leaving = Leaving::new(TURN).or_detach(Some(&mini));
    assert_eq!(
        leaving.question.choices[0],
        "Detach   keep working, come back with servo --on mini -r"
    );
}

#[test]
fn the_wheel_moves_the_row_and_stops_at_either_end() {
    let mut leaving = drawn(TURN);
    assert!(!leaving.wheel(false), "the first row is the end");
    assert!(leaving.wheel(true));
    assert!(!leaving.wheel(true), "no wrap past the last");
    assert_eq!(press(&mut leaving, KeyCode::Enter), Answer::Cancel);
}

#[test]
fn escape_and_ctrl_c_cancel_and_other_keys_answer_nothing() {
    let mut leaving = drawn(TURN);
    assert_eq!(press(&mut leaving, KeyCode::Char('y')), Answer::Stay);
    assert_eq!(press(&mut leaving, KeyCode::Esc), Answer::Cancel);
    assert_eq!(
        leaving.key(
            Keymap::standard(),
            &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
        ),
        Answer::Cancel
    );
}

/// The Enter that ended `/quit` is still on its way, or still held down.
#[test]
fn a_question_nobody_has_seen_or_a_held_key_stops_nothing() {
    let mut unseen = Leaving::new(TURN);
    unseen.stand();
    assert_eq!(press(&mut unseen, KeyCode::Enter), Answer::Stay);
    unseen.shown.set(1);
    unseen.stand();
    press(&mut unseen, KeyCode::Down);
    assert_eq!(
        press(&mut unseen, KeyCode::Enter),
        Answer::Stay,
        "the row it is on was not drawn"
    );
    let mut leaving = drawn(TURN);
    let held = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Repeat);
    assert_eq!(leaving.key(Keymap::standard(), &held), Answer::Stay);
}

/// A terminal that reports a held key as one press after another: however long it is
/// held, it answers nothing until it has been let go for a moment.
#[test]
fn enter_pressed_over_and_over_stops_nothing_until_it_pauses() {
    let mut leaving = Leaving::new(TURN);
    leaving.shown.set(2);
    assert_eq!(press(&mut leaving, KeyCode::Enter), Answer::Stay);
    leaving.stand();
    assert_eq!(press(&mut leaving, KeyCode::Enter), Answer::Stop);
    assert_eq!(
        press(&mut leaving, KeyCode::Enter),
        Answer::Stay,
        "every press starts the wait again"
    );
}

/// Cancelling loses nothing, so no key that does it waits.
#[test]
fn cancelling_does_not_wait() {
    let mut leaving = Leaving::new(TURN);
    leaving.shown.set(2);
    assert_eq!(press(&mut leaving, KeyCode::Esc), Answer::Cancel);
    // On screen, and only just.
    leaving.standing.drawn();
    leaving.standing.caught_up();
    press(&mut leaving, KeyCode::Down);
    assert_eq!(press(&mut leaving, KeyCode::Enter), Answer::Cancel);
}

#[test]
fn counting_again_says_whether_the_words_changed() {
    let mut leaving = drawn(TURN);
    assert!(!leaving.recount(TURN));
    assert!(leaving.recount(Going { agents: 1, ..TURN }));
    assert_eq!(leaving.question.question, "Still running: 1 turn, 1 agent");
}

fn left(going: Going, title: Option<&str>, resting: bool, named: bool) -> Option<String> {
    going.left(title, resting, named)
}

#[test]
fn a_session_that_is_left_is_said_to_go_on_with_what_it_does() {
    let going = Going {
        turns: 1,
        commands: 1,
        agents: 2,
        jobs: 1,
        workflows: 1,
    };
    assert_eq!(
        left(going, Some("Rate limiter"), false, false).as_deref(),
        Some(
            "Rate limiter goes on: 1 turn, 1 command, 1 workflow, 2 agents, 1 job. /sessions shows it."
        )
    );
    // The command has said the rest.
    assert_eq!(
        left(going, None, false, true).as_deref(),
        Some("The previous session goes on: 1 turn, 1 command, 1 workflow, 2 agents, 1 job.")
    );
}

#[test]
fn a_session_left_with_nothing_to_count_is_named_only_when_it_is_not_done() {
    let nothing = Going::default();
    assert_eq!(
        left(nothing, Some("Rate limiter"), false, true).as_deref(),
        Some("Rate limiter is not done yet.")
    );
    assert_eq!(left(nothing, Some("Rate limiter"), true, false), None);
    assert_eq!(left(nothing, Some("Rate limiter"), true, true), None);
}
