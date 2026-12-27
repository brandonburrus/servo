//! A session goes on when the terminal that shows it is gone.

use servo_agent_core::host::HostState;
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, ToolCall};

use super::terminal::Terminal;
use super::*;

/// Lose the terminal by `end` while the reply is being written, and go on in another one.
fn a_reply_goes_on_without(end: impl FnOnce(&mut Terminal)) {
    let home = Home::new();
    let (reply, last_words) = slowly();
    let mock = Mock::start(vec![reply, says("The second answer.")]);
    let mut terminal = Terminal::open(home.path(), &mock, &[]);
    terminal.wait_until_ready();
    terminal.type_at("count for me\r");
    terminal.wait_for("word-3.");
    assert!(!terminal.text().contains("word-40."), "it is over already");
    let host = home.host();
    end(&mut terminal);
    terminal.wait_for_exit();

    let id = host.session.as_str();
    let mut second = Terminal::open(home.path(), &mock, &["session", "resume", id]);
    // All of it, however much of it was written while nobody was there.
    second.wait_for(&last_words);
    second.wait_for("word-1. word-2. word-3.");
    second.wait_until_idle();
    second.type_at("and again\r");
    second.wait_for("The second answer.");
    second.wait_until_idle();
    assert_eq!(home.host().pid, host.pid, "it is the same host");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    drop(second);
    // What its file says follows the session, with nobody there.
    eventually("the host is idle", || home.host().state == HostState::Idle);
    assert_eq!(home.host().title.as_deref(), Some("count for me"));
    home.stop_all();
}

#[test]
fn a_reply_goes_on_without_a_terminal_that_was_killed() {
    a_reply_goes_on_without(|terminal| terminal.signal("KILL"));
}

#[test]
fn a_reply_goes_on_without_a_terminal_that_was_told_to_hang_up() {
    a_reply_goes_on_without(|terminal| terminal.signal("HUP"));
}

#[test]
fn a_reply_goes_on_without_a_window_that_was_closed() {
    a_reply_goes_on_without(Terminal::close);
}

/// The commands of a session are links to the program it runs from.
#[test]
fn the_commands_of_a_session_outlive_the_program_it_was_started_from() {
    let home = Home::new();
    let runs = |answer: &str| {
        let call = Reply {
            tool_calls: vec![ToolCall {
                name: "bash".to_owned(),
                arguments: serde_json::json!({
                    "command": "context usage && echo it-worked",
                    "description": "Look at the context",
                }),
            }],
            ..Reply::default()
        };
        let checked = Reply {
            assert: Assert {
                last_tool_result: Some("it-worked".to_owned()),
                ..Assert::default()
            },
            ..says(answer)
        };
        [call, checked]
    };
    let answers = ["All is well.", "Still well.", "Well to the end."];
    let mock = Mock::start(answers.into_iter().flat_map(runs).collect());
    // As an installed one, since the build under test is shared with other tests.
    let program = home.path().join("servo");
    std::fs::copy(harness::binary("servo-fixture"), &program).expect("installed");
    home.has_run(&program);
    let broken = "#!/bin/sh\necho this is another program\nexit 9\n";

    let mut terminal = Terminal::of(&program, home.path(), &mock, &[], |_| {});
    terminal.wait_until_ready();
    terminal.type_at("look\r");
    terminal.wait_for(answers[0]);
    terminal.wait_until_idle();
    let host = home.host();
    let copies = home.servo().join("programs").canonicalize();
    let runs_from = host.program.canonicalize().expect("it is there");
    assert!(runs_from.starts_with(copies.expect("copies")));

    // An update puts another file in its place.
    let update = home.path().join("update");
    std::fs::copy(&program, home.path().join("servo.old")).expect("kept");
    std::fs::write(&update, broken).expect("downloaded");
    std::fs::rename(&update, &program).expect("replaced");
    terminal.type_at("look again\r");
    terminal.wait_for(answers[1]);
    terminal.wait_until_idle();
    drop(terminal);
    home.stop_all();

    // Another one writes over the file itself, which cannot be done while it runs.
    let program = home.path().join("servo.old");
    let id = host.session.as_str();
    let mut terminal = Terminal::of(
        &program,
        home.path(),
        &mock,
        &["session", "resume", id],
        |_| {},
    );
    terminal.wait_for(answers[1]);
    let host = home.host();
    drop(terminal);
    std::fs::write(&program, broken).expect("overwritten");
    let mut terminal = Terminal::open(home.path(), &mock, &["session", "resume", id]);
    terminal.wait_for(answers[1]);
    terminal.type_at("and now\r");
    terminal.wait_for(answers[2]);
    terminal.wait_until_idle();
    assert_eq!(home.host().pid, host.pid, "it is the same host");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    drop(terminal);
    home.stop_all();
}
