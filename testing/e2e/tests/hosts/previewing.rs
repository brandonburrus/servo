//! A person looks at one session from another, and writes and answers from there.

use servo_agent_core::host::HostState;

use super::commands::DOWN;
use super::opening::{project, saved, saved_in};
use super::terminal::Terminal;
use super::*;

const CTRL_Y: &str = "\u{19}";
const ESC: &str = "\u{1b}";
const RIGHT: &str = "\u{1b}[C";

/// The top edge of the list, which a preview takes the place of.
const LIST: &str = "╭ Sessions ─";

/// Start `task` with nobody there, in a mode that asks about every command.
fn asks_alone(home: &Home, mock: &Mock, task: &str) {
    let args = [
        "run",
        "--detach",
        "--permissions",
        "manual",
        "--on-ask",
        "wait",
        task,
    ];
    let started = home.servo_at(home.path(), mock, &args);
    assert!(started.status.success(), "{started:?}");
    eventually("it asks", || {
        let hosts = home.hosts();
        hosts.iter().any(|host| host.state == HostState::NeedsYou)
    });
}

/// Nothing runs it, and looking does not change that. A message does.
#[test]
fn a_saved_session_is_read_from_the_list_and_a_message_starts_it() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer."), says("A second one.")]);
    saved(&home, &mock);
    let mut terminal = Terminal::open(home.path(), &mock, &["-s"]);
    terminal.wait_for("say something");
    terminal.type_at(RIGHT);
    terminal.wait_for("An answer.");
    terminal.wait_for("Not running. A message starts it again");
    terminal.wait_until_gone(LIST);
    assert!(home.hosts().is_empty(), "looking starts nothing");

    terminal.type_at("go on");
    terminal.wait_for("go on");
    terminal.type_at("\r");
    terminal.wait_for("A second one.");
    terminal.wait_until_gone("Not running");
    let hosts = home.hosts();
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].surfaces, 0, "nobody is there for it");

    // What is half written goes along to the session, and so does a command.
    terminal.type_at("/model");
    terminal.wait_for("/model");
    terminal.type_at("\r");
    terminal.wait_for("needs the session open");
    terminal.type_at("\r");
    terminal.wait_until_ready();
    terminal.wait_for("A second one.");
    terminal.wait_for("/model");
    // The host counts who is there each time it looks, which can be after the screen is ready.
    eventually("it is counted", || home.hosts()[0].surfaces == 1);
    drop(terminal);
    home.stop_all();
}

#[test]
fn a_command_is_allowed_from_the_list_and_the_session_goes_on() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("touch once"), says("It is there now.")]);
    asks_alone(&home, &mock, "change it");
    let mut terminal = Terminal::open(home.path(), &mock, &["-s"]);
    terminal.wait_for("change it");
    terminal.type_at(RIGHT);
    terminal.wait_for("Run this command?");
    terminal.wait_for("touch once");
    // Going back is no answer.
    terminal.type_at(ESC);
    terminal.wait_for(LIST);
    assert_eq!(home.hosts()[0].state, HostState::NeedsYou);

    terminal.type_at(RIGHT);
    terminal.wait_for("Run this command?");
    terminal.mark(DOWN, "Once");
    terminal.press_until_gone("\r", "Run this command?");
    terminal.wait_for("It is there now.");
    assert!(home.path().join("once").exists());
    assert_eq!(home.hosts()[0].surfaces, 0);
    terminal.type_at(ESC);
    terminal.wait_for(LIST);
    terminal.type_at(ESC);
    assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
    home.stop_all();
}

/// It comes up while they write, so it waits until they ask for it. The first answer counts,
/// whoever gives it.
#[test]
fn a_question_waits_for_what_is_written_and_goes_when_it_is_answered_elsewhere() {
    let home = Home::new();
    let mock = Mock::start(vec![
        says("An answer."),
        calls("touch once"),
        says("It is there now."),
    ]);
    let args = ["--permissions", "manual", "-p", "say something"];
    let mut there = Terminal::open(home.path(), &mock, &args);
    there.wait_for("An answer.");
    let mut here = Terminal::open(home.path(), &mock, &["-s"]);
    here.wait_for("say something");
    here.type_at(RIGHT);
    here.wait_for("An answer.");
    here.type_at("not yet");
    here.wait_for("not yet");

    there.type_at("change it\r");
    there.wait_for("Run this command?");
    here.wait_for("It asks something");
    assert!(!here.text().contains("Run this command?"));
    here.type_at(CTRL_Y);
    here.wait_for("Run this command?");
    there.mark(DOWN, "Once");
    there.press_until_gone("\r", "Run this command?");
    here.wait_until_gone("Run this command?");
    here.wait_for("It is there now.");
    here.wait_for("not yet");
    drop(here);
    // It is still open there.
    there.wait_for("It is there now.");
    drop(there);
    home.stop_all();
}

/// Reading takes nothing from the project, and a session that is started does.
#[test]
fn a_project_is_asked_about_before_a_message_starts_its_session() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer."), says("A second one.")]);
    saved_in(&project(&home), &home, &mock);
    let mut terminal = Terminal::open(home.path(), &mock, &["-s"]);
    terminal.wait_for("No sessions yet");
    terminal.type_at("\t");
    terminal.wait_for("say something");
    terminal.type_at(RIGHT);
    terminal.wait_for("An answer.");
    terminal.type_at("go on");
    terminal.wait_for("go on");
    terminal.type_at("\r");
    terminal.wait_for("Trust this project?");
    terminal.press_until_gone(ESC, "Trust this project?");
    terminal.wait_for("its project is not trusted");
    terminal.wait_for("go on");
    assert!(home.hosts().is_empty());

    terminal.type_at("\r");
    terminal.wait_for("Trust this project?");
    terminal.mark(DOWN, "Trust");
    terminal.type_at("\r");
    terminal.wait_for("A second one.");
    drop(terminal);
    home.stop_all();
}
