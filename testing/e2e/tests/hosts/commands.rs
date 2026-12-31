//! What a person does to a session beside talking to it, from a terminal that only shows it.
//!
//! Most of it comes to the same wherever the session runs, so those flows are the
//! terminal's own (`tests/tui/hosted.rs`).

use servo_agent_e2e::common::agents::{says as answers, to};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::ToolCall;

use super::switching::both;
use super::terminal::Terminal;
use super::*;

pub(crate) const DOWN: &str = "\u{1b}[B";
const CTRL_Y: &str = "\u{19}";

fn runs_command(command: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({"command": command, "description": "Try it"}),
        }],
        ..Reply::default()
    }
}

/// A command in the host opens another session, which gets a host of its own, and reports
/// after that.
#[test]
fn a_fork_has_a_host_of_its_own_beside_that_of_the_session_it_was_made_from() {
    let home = Home::new();
    let mock = Mock::start(vec![
        says("The first answer."),
        says("The second answer."),
        says("The answer of the fork."),
    ]);
    let mut terminal = Terminal::open(home.path(), &mock, &[]);
    terminal.wait_until_ready();
    terminal.type_at("say something\r");
    terminal.wait_for("The first answer.");
    terminal.wait_until_idle();
    terminal.type_at("say more\r");
    terminal.wait_for("The second answer.");
    terminal.wait_until_idle();
    let source = home.host();

    terminal.type_at("/fork 1\r");
    terminal.wait_for("Forked at turn 1. This is the copy");
    let (from, fork) = both(&home, &source);
    assert_eq!(from.pid, source.pid, "nothing ended it");
    terminal.type_at("say it another way\r");
    terminal.wait_for("The answer of the fork.");
    terminal.wait_until_idle();
    let asked = mock.requests()[2].to_string();
    assert!(asked.contains("The first answer."), "{asked}");
    assert!(!asked.contains("The second answer."), "{asked}");
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
    eventually("the fork ended", || !runs(fork.pid));
    assert_eq!(home.host().pid, source.pid);
    home.stop_all();
    eventually("nothing is left", || home.nothing_runs());
}

/// The theme is the owner's and not the folder's, which another session can have removed.
#[test]
fn a_theme_is_chosen_and_saved_when_the_folder_of_the_terminal_is_gone() {
    let home = Home::new();
    let folder = home.path().join("removed");
    std::fs::create_dir(&folder).expect("a folder");
    let mock = Mock::start(Vec::new());
    let program = harness::binary("servo-fixture");
    let mut terminal = Terminal::of(&program, home.path(), &mock, &[], |command| {
        command.cwd(&folder);
    });
    terminal.wait_until_ready();
    // The session is open once it answers this.
    terminal.type_at("/theme nope\r");
    terminal.wait_for("No theme is named nope");
    std::fs::remove_dir(&folder).expect("it is empty");

    terminal.type_at("/theme ansi\r");
    terminal.wait_for("The theme is now ansi");
    let config = std::fs::read_to_string(home.servo().join("config.json"));
    assert!(config.expect("a config").contains("\"ansi\""));
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
    eventually("nothing is left", || home.nothing_runs());
}

/// There is no such turn to fork at, and then nothing is opened and nothing ends.
#[test]
fn a_command_that_fails_in_the_host_says_why_and_changes_nothing() {
    let home = Home::new();
    let mock = Mock::start(vec![says("The first answer.")]);
    let mut terminal = Terminal::open(home.path(), &mock, &[]);
    terminal.wait_until_ready();
    terminal.type_at("say something\r");
    terminal.wait_for("The first answer.");
    terminal.wait_until_idle();
    let host = home.host();
    terminal.type_at("/fork 9\r");
    terminal.wait_for("Error: ");
    assert_eq!(home.host().pid, host.pid);
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
}

/// Either terminal can answer, and the other one has nothing left to answer then.
#[test]
fn what_an_agent_asks_is_answered_in_one_of_two_terminals() {
    let home = Home::new();
    let config = home.servo().join("config.json");
    let own = "{\n  // no sandbox on this machine\n  \"sandbox\": {\"mode\": \"none\"},\n  \
               \"permissions\": {\"mode\": \"manual\", \"commands\": {\"agent\": \"allow\"}}\n}\n";
    std::fs::write(&config, own).expect("a config");
    let mock = Mock::start(vec![
        to("lead it", runs_command("agent start 'sweep up'")),
        to("lead it", answers("it is at it")),
        to("sweep up", runs_command("touch once")),
        to("sweep up", runs_command("mkdir kept")),
        to("sweep up", runs_command("mkdir kept/more")),
        to("sweep up", runs_command("touch never")),
        to("sweep up", answers("it is swept")),
        to("lead it", answers("noted")),
    ]);
    let mut one = Terminal::open(home.path(), &mock, &[]);
    one.wait_until_ready();
    one.type_at("lead it\r");
    one.wait_for("it is at it");
    let id = home.host().session;
    let mut other = Terminal::open(home.path(), &mock, &["session", "resume", id.as_str()]);
    let has = |name: &str| home.path().join(name).exists();

    for terminal in [&mut one, &mut other] {
        terminal.wait_for("1 agent needs permission");
    }
    one.press_until(CTRL_Y, "Command: touch once");
    one.mark(DOWN, "Once");
    one.press_until_gone("\r", "Command: touch once");
    eventually("the first command ran", || has("once"));

    other.press_until(CTRL_Y, "Command: mkdir kept");
    other.mark(DOWN, "This session");
    other.mark(DOWN, "Always");
    other.press_until("\r", "in your config");
    other.press_until_gone("\r", "in your config");
    // What was allowed for good is not asked about again.
    eventually("the third command ran", || has("kept/more"));
    let written = std::fs::read_to_string(&config).expect("read");
    assert!(
        written.contains("// no sandbox on this machine"),
        "{written}"
    );
    assert_eq!(written.matches("mkdir").count(), 1, "{written}");

    one.press_until(CTRL_Y, "Command: touch never");
    other.press_until(CTRL_Y, "Command: touch never");
    one.type_at("\u{1b}");
    for terminal in [&mut one, &mut other] {
        terminal.wait_until_gone("Command: touch never");
    }
    one.wait_for("noted");
    one.wait_until_idle();
    assert!(!has("never"));
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    drop(other);
    // The last terminal is the one that ends the session.
    eventually("the other terminal is gone", || home.host().surfaces == 1);
    // It hears of that by the next time its host looks. Until then it leaves the session to
    // the other one.
    std::thread::sleep(Duration::from_millis(300));
    one.type_at("/quit\r");
    assert_eq!(one.wait_for_exit(), 0, "{}", one.last_words());
    eventually("the host ended", || home.hosts().is_empty());
}

/// The plugins of the terminal's own process would draw the same with nothing to draw it
/// from.
#[test]
fn what_a_plugin_draws_around_the_prompt_is_the_hosts_and_there_once() {
    let home = Home::new();
    let mock = Mock::start(vec![says("The first answer.")]);
    let program = harness::binary("servo-fixture");
    let mut terminal = Terminal::of(&program, home.path(), &mock, &[], |command| {
        command.env("FIXTURE_DRAWS", "1");
    });
    // The prompt is there before the session is.
    eventually("the session has a host", || !home.hosts().is_empty());
    let host = home.host();
    let status = format!("status of {}", host.pid);
    let drawn = format!("drawn by {}", host.pid);
    let there_once = |terminal: &mut Terminal| {
        terminal.wait_for(&status);
        terminal.wait_for(&drawn);
        let shown = terminal.text();
        assert_eq!(shown.matches("status of").count(), 1, "{shown}");
        assert_eq!(shown.matches("drawn by").count(), 1, "{shown}");
    };
    there_once(&mut terminal);
    terminal.type_at("say something\r");
    terminal.wait_for("The first answer.");
    terminal.wait_until_idle();
    there_once(&mut terminal);

    // Another session is another process, and so is what it draws.
    terminal.type_at("/new\r");
    let (_, next) = both(&home, &host);
    terminal.wait_for(&format!("status of {}", next.pid));
    terminal.wait_for(&format!("drawn by {}", next.pid));
    let shown = terminal.text();
    assert_eq!(shown.matches("drawn by").count(), 1, "{shown}");
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
    home.stop_all();
}
