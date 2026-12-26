//! A person starts sessions from the list, and stays there or goes along.

use servo_agent_core::host::HostState;

use super::commands::DOWN;
use super::opening::{project, saved_in};
use super::terminal::Terminal;
use super::*;

const CTRL_N: &str = "\u{e}";
const ALT_ENTER: &str = "\u{1b}\r";
const ESC: &str = "\u{1b}";

/// The top edges of the list, and of what takes its place.
const LIST: &str = "╭ Sessions ─";
const TASK: &str = "╭ New session ─";

#[test]
fn a_task_from_the_list_runs_with_nobody_there() {
    let home = Home::new();
    let mock = Mock::start(vec![says("It is jotted down."), says("Fixed as well.")]);
    let mut terminal = Terminal::open(home.path(), &mock, &[]);
    terminal.wait_until_ready();
    eventually("it has a host", || home.hosts().len() == 1);
    let open = home.host();
    terminal.type_at("/sessions\r");
    terminal.wait_for(LIST);
    terminal.type_at(CTRL_N);
    terminal.wait_for(TASK);
    terminal.type_at("jot it down");
    terminal.wait_for("jot it down");
    terminal.type_at("\r");
    terminal.wait_for("Started jot it down");
    terminal.wait_for("It is jotted down.");
    let hosts = home.hosts();
    assert_eq!(hosts.len(), 2, "{hosts:?}");
    let new = hosts.iter().find(|host| host.pid != open.pid);
    let new = new.expect("a new one");
    assert_eq!((new.surfaces, &new.cwd), (0, &open.cwd));

    // Not every terminal tells Ctrl+Enter from Enter.
    terminal.type_at(CTRL_N);
    terminal.wait_for(TASK);
    terminal.type_at("fix it");
    terminal.wait_for("fix it");
    terminal.type_at(ALT_ENTER);
    terminal.wait_until_gone(TASK);
    terminal.wait_until_gone(LIST);
    terminal.wait_for("Fixed as well.");
    drop(terminal);
    home.stop_all();
}

/// The other project is asked about first, and the task is still there when the answer is no.
#[test]
fn a_task_starts_in_another_project_once_that_is_trusted() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer."), says("Done over there.")]);
    let folder = project(&home);
    saved_in(&folder, &home, &mock);
    let mut terminal = Terminal::open(home.path(), &mock, &["-s"]);
    terminal.wait_for("No sessions yet");
    terminal.type_at(CTRL_N);
    terminal.wait_for(TASK);
    terminal.type_at("over there");
    terminal.wait_for("over there");
    terminal.type_at("\t");
    terminal.wait_for("New session › Folder");
    terminal.type_at("/");
    terminal.wait_for("Name or path");
    let path = folder.to_str().expect("a name");
    terminal.type_at(path);
    terminal.type_at("\r");
    terminal.wait_until_gone("› Folder");
    terminal.wait_for("over there");
    terminal.type_at("\r");
    terminal.wait_for("Trust this project?");
    terminal.press_until_gone(ESC, "Trust this project?");
    terminal.wait_for("its project is not trusted");
    terminal.wait_for("over there");
    assert!(home.hosts().is_empty());

    terminal.type_at("\r");
    terminal.wait_for("Trust this project?");
    terminal.press_until(DOWN, "\u{203a} Trust");
    terminal.type_at("\r");
    terminal.wait_for("Started over there");
    terminal.wait_for("Done over there.");
    let host = home.host();
    assert_eq!(host.cwd, folder.canonicalize().expect("a path"));
    drop(terminal);
    home.stop_all();
}

/// It shows what is wrong, and what was written is not lost.
#[test]
fn a_task_that_cannot_start_stays_and_one_that_fails_later_is_in_the_list() {
    let home = Home::new();
    let refused = Reply {
        status: Some(400),
        ..Reply::default()
    };
    let mock = Mock::start(vec![refused]);
    let mut terminal = Terminal::open(home.path(), &mock, &["-s"]);
    terminal.wait_for("No sessions yet");
    let config = home.servo().join("config.json");
    let before = std::fs::read(&config).ok();
    std::fs::write(&config, r#"{"model": 1}"#).expect("a broken config");
    terminal.type_at(CTRL_N);
    terminal.wait_for(TASK);
    terminal.type_at("break it");
    terminal.type_at("\r");
    terminal.wait_for("It did not start");
    terminal.wait_for("break it");
    match before {
        Some(before) => std::fs::write(&config, before).expect("as it was"),
        None => std::fs::remove_file(&config).expect("as it was"),
    }

    terminal.type_at("\r");
    terminal.wait_for("Finished");
    terminal.wait_for("✗ break it");
    eventually("it is over", || home.host().state == HostState::Idle);
    drop(terminal);
    home.stop_all();
}

/// Whoever says more than `servo` wants a session.
#[test]
fn plain_servo_opens_the_list_when_the_user_config_says_so() {
    let home = Home::new();
    let config = r#"{"tui": {"start": "sessions"}}"#;
    std::fs::write(home.servo().join("config.json"), config).expect("a config");
    let mock = Mock::start(vec![says("An answer.")]);
    let mut list = Terminal::open(home.path(), &mock, &[]);
    list.wait_for(LIST);
    assert!(home.hosts().is_empty(), "it starts nothing");
    list.type_at(ESC);
    assert_eq!(list.wait_for_exit(), 0, "{}", list.last_words());

    let mut session = Terminal::open(home.path(), &mock, &["-p", "say something"]);
    session.wait_for("An answer.");
    drop(session);
    home.stop_all();
}
