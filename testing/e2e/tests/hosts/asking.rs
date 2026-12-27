//! What a session asks while no terminal is there to answer.

use servo_agent_core::host::HostState;

use super::commands::DOWN;
use super::terminal::Terminal;
use super::waiting::Waiting;
use super::*;

/// A terminal whose session asks whether it may run `command`.
fn asking(home: &Home, mock: &Mock, command: &str) -> Terminal {
    let args = ["--permissions", "manual", "-p", "change it"];
    let mut terminal = Terminal::open(home.path(), mock, &args);
    terminal.wait_for(&format!("Command: {command}"));
    terminal
}

fn needs_you(home: &Home) -> bool {
    home.host().state == HostState::NeedsYou
}

/// The session goes on without the person, and shows them what became of it.
#[test]
fn a_question_is_refused_once_nobody_has_been_there_for_the_time_the_user_set() {
    let home = Home::new();
    let config = r#"{"session": {"on_ask_detached": "1s"}}"#;
    std::fs::write(home.servo().join("config.json"), config).expect("a config");
    let mock = Mock::start(vec![calls("touch never"), says("I went on without you.")]);
    let mut terminal = asking(&home, &mock, "touch never");
    // It is for as long as it takes while a terminal shows it.
    std::thread::sleep(Duration::from_millis(1500));
    terminal.catch_up();
    assert!(needs_you(&home), "{}", terminal.text());

    terminal.signal("KILL");
    terminal.wait_for_exit();
    eventually("it went on", || home.host().state == HostState::Idle);
    let why = "and nobody is there to give it. Nothing on the line ran";
    let told = mock.requests()[1].to_string();
    assert!(told.contains(why), "{told}");

    let id = home.host().session.to_string();
    let mut back = Terminal::open(home.path(), &mock, &["session", "resume", &id]);
    back.wait_for("needs the owner's permission");
    back.wait_for("I went on without you.");
    back.wait_until_idle();
    assert!(!home.path().join("never").exists());
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    drop(back);
    home.stop_all();
}

#[test]
fn a_question_waits_for_whoever_comes_back() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("touch once"), says("It is done.")]);
    let mut terminal = asking(&home, &mock, "touch once");
    let id = home.host().session.to_string();
    terminal.signal("KILL");
    terminal.wait_for_exit();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(needs_you(&home));

    let mut back = Terminal::open(home.path(), &mock, &["session", "resume", &id]);
    back.wait_for("Command: touch once");
    back.press_until(DOWN, "\u{203a} Once");
    back.press_until_gone("\r", "Run this command?");
    back.wait_for("It is done.");
    back.wait_until_idle();
    assert!(home.path().join("once").exists());
    drop(back);
    home.stop_all();
}

/// Whoever starts a run can say what becomes of its questions, and it goes before the config.
#[test]
fn a_detached_run_asks_whoever_comes_as_long_as_it_was_told_to() {
    let home = Home::new();
    let config = r#"{"session": {"on_ask_detached": "refuse"}}"#;
    std::fs::write(home.servo().join("config.json"), config).expect("a config");
    // Somebody waits for each run before it asks.
    let later = |command| Reply {
        delay_ms: 1_000,
        ..calls(command)
    };
    let replies = vec![
        later("touch never"),
        says("I went on without you."),
        later("touch once"),
        says("It is done."),
    ];
    let mock = Mock::start(replies);
    let run = |on_ask: &[&str]| {
        let args = [&["run", "-d", "--permissions", "manual"], on_ask, &["go"]].concat();
        let id = printed(&home.servo_at(home.path(), &mock, &args));
        id.trim_end().to_owned()
    };
    let answer = |id: &str| printed(&home.servo_at(home.path(), &mock, &["session", "wait", id]));

    let refused = run(&[]);
    assert_eq!(answer(&refused), "I went on without you.\n");
    home.stop_all();

    let waits = run(&["--on-ask", "wait"]);
    let mut told = Waiting::start(&home, &mock, &waits, &[]);
    told.hears(&format!("Needs you: permission (session {waits})"));
    eventually("it asks", || needs_you(&home));
    let mut terminal = Terminal::open(home.path(), &mock, &["session", "resume", &waits]);
    terminal.wait_for("Command: touch once");
    terminal.press_until(DOWN, "\u{203a} Once");
    terminal.press_until_gone("\r", "Run this command?");
    terminal.wait_for("It is done.");
    let (code, said, heard) = told.end();
    assert_eq!((code, said.as_str()), (Some(0), "It is done.\n"), "{heard}");
    assert_eq!(heard.matches("Needs you").count(), 1, "{heard}");
    assert!(home.path().join("once").exists() && !home.path().join("never").exists());
    drop(terminal);
    home.stop_all();
}
