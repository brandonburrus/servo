//! A session in a process of its own, behind the keychain prompt of another servo.

use std::fs::File;

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

use super::terminal::Terminal;
use super::*;

/// Have another servo at the keychain that holds the key of `mock`, until the lock that this
/// gives back is let go of.
pub(super) fn keychain_of_another(home: &Home, mock: &Mock) -> File {
    let provider = serde_json::json!({"api": "chat_completions", "base_url": mock.base_url()});
    let config = serde_json::json!({"providers": {"mock": provider}});
    std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
    std::fs::write(
        home.path().join("secrets.json"),
        r#"{"servo-agent/provider/mock":"sk-host-e2e"}"#,
    )
    .expect("a keychain");
    let lock = File::create(home.servo().join("secrets-index.lock")).expect("a lock file");
    lock.lock().expect("a free lock");
    lock
}

/// A terminal whose session has been sent a message and waits for its key.
fn waiting(home: &Home, mock: &Mock) -> Terminal {
    let program = harness::binary("servo-fixture");
    let mut terminal = Terminal::of(&program, home.path(), mock, &[], |command| {
        command.env(
            "SERVO_SECRETS_TEST_BACKEND",
            home.path().join("secrets.json"),
        );
        command.env_remove("SERVO_API_KEY_ENV");
    });
    terminal.wait_until_ready();
    terminal.type_at("hello\r");
    terminal.wait_for("Waiting for OS Keychain...");
    terminal
}

#[test]
fn a_terminal_says_that_its_host_waits_for_the_keychain() {
    let home = Home::new();
    let mock = Mock::start(vec![says("my turn now")]);
    let lock = keychain_of_another(&home, &mock);
    let mut terminal = waiting(&home, &mock);
    assert_eq!(mock.received(), 0);

    drop(lock);
    terminal.wait_for("my turn now");
    terminal.wait_until_idle();
    assert!(!terminal.text().contains("Keychain"), "{}", terminal.text());
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0);
}

/// Nobody needs the key once the session is over, and whoever has the keychain can keep it
/// for hours.
#[test]
fn a_host_that_is_stopped_at_the_keychain_ends_at_once() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let _lock = keychain_of_another(&home, &mock);
    let mut terminal = waiting(&home, &mock);
    let host = home.host();
    stop(&host);
    eventually("the host ended", || !runs(host.pid));
    terminal.wait_for_exit();
    assert_eq!(mock.received(), 0);
}
