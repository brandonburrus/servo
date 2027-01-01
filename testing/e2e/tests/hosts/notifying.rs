//! The owner hears of a session that no terminal shows, and of one whose terminal is not in
//! front.

use servo_agent_core::host::{HostState, NewsKind};
use servo_agent_e2e::common::agents::to;
use servo_agent_e2e::common::harness::notified;
use servo_agent_e2e::common::mock::Mock;

use portable_pty::CommandBuilder;

use super::terminal::Terminal;
use super::*;

/// A command that the owner is asked about, once whoever sent the message had time to leave.
fn asks_later() -> Reply {
    Reply {
        delay_ms: 2_000,
        ..calls("touch asked-first")
    }
}

/// Have a session ask for something after its terminal is gone, and give its host.
fn asked_alone(home: &Home, mock: &Mock) -> HostRecord {
    let mut terminal = Terminal::open(home.path(), mock, &["--permissions", "manual"]);
    terminal.wait_until_ready();
    terminal.type_at("tidy up\r");
    eventually("the model has the message", || mock.received() == 1);
    terminal.close();
    terminal.wait_for_exit();
    let asking = || {
        let mut hosts = home.hosts().into_iter();
        hosts.find(|host| host.state == HostState::NeedsYou && host.news.is_some())
    };
    eventually("the session asks", || asking().is_some());
    asking().expect("it still does")
}

#[test]
fn a_question_that_no_terminal_shows_reaches_the_owner() {
    let home = Home::new();
    let mock = Mock::start(vec![asks_later()]);
    let mut other = Terminal::open(home.path(), &mock, &[]);
    other.wait_until_ready();

    let host = asked_alone(&home, &mock);
    assert_eq!(host.surfaces, 0);
    assert_eq!(host.line.as_deref(), Some("Run `touch asked-first`?"));
    let news = host.news.expect("there is some");
    assert_eq!(news.kind, NewsKind::NeedsYou);
    assert_eq!(news.line, "Needs you: permission");
    eventually("it is shown", || !notified(home.path()).is_empty());
    let id = &host.session;
    other.wait_for("tidy up needs you: permission");
    other.wait_for(&format!("servo session resume {id}"));
    // The question still waits, and is not told again.
    assert_eq!(notified(home.path()), ["tidy up: Needs you: permission"]);

    // The empty session ends by itself, which must not come while all are asked to end.
    drop(other);
    eventually("the empty session ended", || home.hosts().len() == 1);
    home.stop_all();
}

#[test]
fn a_question_that_a_terminal_shows_is_no_notification() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("touch asked-first")]);
    let mut terminal = Terminal::open(home.path(), &mock, &["--permissions", "manual"]);
    terminal.wait_until_ready();
    terminal.type_at("tidy up\r");
    terminal.wait_for("touch asked-first");
    eventually("the host knows", || {
        home.host().state == HostState::NeedsYou
    });
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(home.host().news, None);
    assert_eq!(notified(home.path()), [""; 0]);
    home.stop_all();
}

#[test]
fn the_owner_can_turn_the_notification_off() {
    let home = Home::new();
    let config = r#"{"tui": {"notifications": {"detached": "off"}}}"#;
    std::fs::write(home.servo().join("config.json"), config).expect("write");
    let mock = Mock::start(vec![asks_later()]);
    let host = asked_alone(&home, &mock);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(notified(home.path()), [""; 0]);
    // Another terminal still finds it.
    assert_eq!(host.news.expect("news").line, "Needs you: permission");
    home.stop_all();
}

/// Make the terminal of a program Ghostty.
fn ghostty(command: &mut CommandBuilder) {
    command.env("TERM_PROGRAM", "ghostty");
}

/// A Ghostty window on the test build.
fn window(home: &Home, mock: &Mock, args: &[&str]) -> Terminal {
    let program = harness::binary("servo-fixture");
    let mut terminal = Terminal::of(&program, home.path(), mock, args, ghostty);
    terminal.wait_until_ready();
    terminal
}

/// The host leaves a session to the terminal that shows it, so the owner is told once.
#[test]
fn a_question_in_a_window_that_is_not_in_front_is_told_by_its_terminal_alone() {
    let home = Home::new();
    let mock = Mock::start(vec![
        asks_later(),
        calls("touch asked-again"),
        says("all tidy"),
    ]);
    let mut terminal = window(&home, &mock, &["--permissions", "manual"]);
    terminal.type_at("tidy up\r");
    eventually("the model has the message", || mock.received() == 1);
    terminal.comes_to_front(false);
    terminal.wait_for("touch asked-first");
    terminal.until_notified(1);

    // Whoever is back sees the next question for themselves, and how it went.
    terminal.comes_to_front(true);
    terminal.press_until("\r", "touch asked-again");
    terminal.press_until("\r", "all tidy");
    terminal.wait_until_idle();
    terminal.catch_up();
    assert_eq!(terminal.notified(), ["tidy up: Needs you: permission"]);
    assert_eq!(notified(home.path()), [""; 0]);
    home.stop_all();
}

/// The end of the turn is not the end of the work while an agent has yet to answer.
#[test]
fn work_with_an_agent_in_it_is_told_once_when_all_of_it_is_over() {
    let home = Home::new();
    let mock = Mock::start(vec![
        to("lead it", calls("agent start --name helper 'sweep up'")),
        Reply {
            delay_ms: 3_000,
            ..to("sweep up", says("swept"))
        },
        to("lead it", says("it is on its way")),
        to("lead it", says("all is swept")),
    ]);
    let mut terminal = window(&home, &mock, &[]);
    terminal.type_at("lead it\r");
    eventually("the model has the message", || mock.received() >= 1);
    terminal.comes_to_front(false);
    terminal.wait_for("it is on its way");
    assert_eq!(terminal.notified(), [""; 0]);
    terminal.wait_for("all is swept");
    terminal.until_notified(1);
    terminal.catch_up();
    let told = terminal.notified();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with("lead it: Finished in "), "{told:?}");
    assert_eq!(notified(home.path()), [""; 0]);
    home.stop_all();
}

#[test]
fn a_turn_that_fails_is_told_and_one_that_was_short_is_not() {
    let home = Home::new();
    let failed = Reply {
        status: Some(400),
        delay_ms: 1_000,
        ..Reply::default()
    };
    let mock = Mock::start(vec![says("that was quick"), failed]);
    let mut terminal = window(&home, &mock, &[]);
    terminal.comes_to_front(false);
    terminal.type_at("tidy up\r");
    terminal.wait_for("that was quick");
    terminal.wait_until_idle();
    terminal.type_at("again\r");
    terminal.until_notified(1);
    assert_eq!(terminal.notified(), ["tidy up: Stopped: error"]);
    home.stop_all();
}
