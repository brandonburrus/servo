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
};

#[test]
fn the_question_names_what_is_going_and_nothing_else() {
    let said = |turns, commands, agents, jobs| {
        Going {
            turns,
            commands,
            agents,
            jobs,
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
