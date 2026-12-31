//! What the model asks with `ask-user`, and how its answers reach it.

use super::terminal::Terminal;
use super::*;

const THREE: &str = "ask-user -t Storage -c Postgres -r SQLite 'Which database?' \
                     --and -t Migration -c Now -c Later 'When do old rows move?' \
                     --and -t Naming 'What is the table called?'";
const LATER: &str = "ask-user --later -t Naming -c rows -c lines 'What is the table called?'";
const LEFT: &str = "\u{1b}[D";
const RIGHT: &str = "\u{1b}[C";
const UP: &str = "\u{1b}[A";
const CTRL_Y: &str = "\u{19}";

/// Nothing is sent before the summary, where an answer can still be changed.
#[test]
fn several_questions_are_answered_changed_and_sent_together() {
    let home = Home::new();
    let mock = Mock::start(vec![calls(THREE), says("Thank you.")]);
    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "design it"]);
    terminal.wait_for("Which database?");
    // The recommended choice is where the selection starts, though it is not the first.
    terminal.wait_until_marked("SQLite");
    terminal.press_until("\r", "When do old rows move?");
    terminal.press_until(RIGHT, "What is the table called?");
    terminal.catch_up();
    terminal.type_at("rows");
    terminal.wait_for("rows");
    terminal.press_until("\r", "Your answers");
    terminal.wait_for("Not answered");
    terminal.wait_for("Send 2 of 3");
    assert_eq!(mock.received(), 1, "nothing is sent before the summary");

    terminal.press_until(LEFT, "Which database?");
    terminal.mark(UP, "Postgres");
    terminal.press_until("\r", "When do old rows move?");
    terminal.press_until(RIGHT, "Your answers");
    terminal.press_until_gone("\r", "Your answers");
    terminal.wait_for("Thank you.");
    let told = mock.requests()[1].to_string();
    let answers = r"[Storage]\nPostgres\n\n[Migration]\n(not answered)\n\n[Naming]\nrows";
    assert!(told.contains(answers), "{told}");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    drop(terminal);
    home.stop_all();
}

/// The turn goes on, and the answer is in the request after it.
#[test]
fn a_question_that_waits_is_answered_while_the_turn_runs() {
    let home = Home::new();
    let slow = calls("until [ -e answered ]; do sleep 0.1; done");
    let mock = Mock::start(vec![calls(LATER), slow, says("Rows it is.")]);
    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "design it"]);
    terminal.wait_for("Naming waits for your answer");
    eventually("it goes on", || mock.received() == 2);
    let printed = mock.requests()[1].to_string();
    assert!(
        printed.contains("is waiting for the user. Go on with what does not depend on it."),
        "{printed}"
    );
    terminal.press_until(CTRL_Y, "What is the table called?");
    terminal.press_until_gone("\r", "What is the table called?");
    terminal.wait_until_gone("waits for your answer");
    std::fs::write(home.path().join("answered"), "").expect("a file");
    terminal.wait_for("Rows it is.");
    let asked = &mock.requests()[2];
    let last = asked["messages"].as_array().expect("messages").last();
    let last = last.expect("a message").to_string();
    assert!(
        last.contains("What is the table called?") && last.contains("rows"),
        "{last}"
    );
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    drop(terminal);
    home.stop_all();
}

/// It outlives the process that asked it, and its answer starts a turn.
#[test]
fn a_question_that_waits_is_open_after_a_resume() {
    let home = Home::new();
    let mock = Mock::start(vec![calls(LATER), says("I go on."), says("Lines it is.")]);
    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "design it"]);
    terminal.wait_for("I go on.");
    terminal.wait_until_idle();
    let id = home.host().session.to_string();
    terminal.signal("KILL");
    terminal.wait_for_exit();
    home.stop_all();

    let mut back = Terminal::open(home.path(), &mock, &["session", "resume", &id]);
    back.wait_for("Naming waits for your answer");
    back.press_until(CTRL_Y, "What is the table called?");
    back.mark(commands::DOWN, "lines");
    back.press_until_gone("\r", "What is the table called?");
    back.wait_for("Lines it is.");
    let told = mock.requests()[2].to_string();
    assert!(told.contains("lines"), "{told}");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    drop(back);
    home.stop_all();
}
