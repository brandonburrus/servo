//! A terminal beside which another Servo is installed.

use servo_agent_plugin_sdk::{UpdateAdmin as _, UpdateCheck};

use super::*;
use crate::update::installed::By;
use crate::update::version::Version;

/// Later than any that runs these tests.
const NEWER: &str = "999.0.0";

/// Have the program in `bin` be a Servo of `version`, as an update does it.
fn installs(bin: &Path, version: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(bin).expect("a folder");
    scripted(bin, &format!("echo '{version} (a-target)'"))
}

/// A terminal that looks for no updates by itself, and the Servo in `bin` that it came from.
fn from_a_release(root: &Path, by: By) -> Hosted {
    let config = root.join("home/.servo/config.json");
    let text = std::fs::read_to_string(&config).expect("a config");
    let mut read: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    read["update"] = json!({"check": false});
    std::fs::write(&config, read.to_string()).expect("written");
    let terminal = hosted(root);
    let program = installs(&root.join("bin"), SERVO_VERSION);
    terminal.updates.is_installed_at(program, by);
    terminal
}

#[test]
fn a_session_goes_on_in_the_servo_that_was_installed_beside_its_terminal() {
    at_home(
        "host::hosted::tests::renewing::a_session_goes_on_in_the_servo_that_was_installed_beside_its_terminal",
        |root| async move {
            let terminal = from_a_release(&root, By::Release);
            let session = terminal.create(new_in(&root)).await.expect("it opens");
            let session = session.session;
            let id = session.id();
            assert!(terminal.updates.sessions_move());
            assert!(!terminal.moves_on(&id).await, "nothing is newer");
            let news = terminal.news().await;
            assert!(
                !news.iter().any(|line| line.contains("installed")),
                "{news:?}"
            );

            installs(&root.join("bin"), "0.0.1");
            assert!(!terminal.moves_on(&id).await, "it is older");
            let program = installs(&root.join("bin"), NEWER);
            assert!(terminal.moves_on(&id).await);
            let other = SessionId::new(STORED);
            assert!(!terminal.moves_on(&other).await, "another is on screen");
            let line = format!(
                "Servo {NEWER} is installed. This session moves to it the next time it is idle"
            );
            assert_eq!(terminal.news().await, [line]);
            assert_eq!(terminal.news().await, [""; 0], "it is said once");

            assert!(terminal.updates.moves().is_none(), "nobody has left it");
            terminal.move_on(&id);
            let (command, version) = terminal.updates.moves().expect("it goes on");
            assert_eq!(Some(version), Version::parse(NEWER));
            assert_eq!(command.get_program(), program.as_os_str());
            let given: Vec<_> = command.get_args().collect();
            assert_eq!(given, ["session", "resume", id.as_str()]);
            terminal
                .close(session, EndReason::Completed)
                .await
                .expect("it ends");
        },
    );
}

#[test]
fn an_update_that_somebody_else_installed_is_not_installed_again() {
    at_home(
        "host::hosted::tests::renewing::an_update_that_somebody_else_installed_is_not_installed_again",
        |root| async move {
            let terminal = from_a_release(&root, By::Release);
            installs(&root.join("bin"), NEWER);
            let updates = &terminal.updates;
            updates.install("998.0.0").await.expect("it is there");
            let program = std::fs::read_to_string(root.join("bin/servo")).expect("a program");
            assert!(program.contains(NEWER), "it was left alone");
            assert_eq!(terminal.news().await, [""; 0], "whoever asked was told");
        },
    );
}

#[test]
fn a_terminal_that_was_built_from_source_stays() {
    at_home(
        "host::hosted::tests::renewing::a_terminal_that_was_built_from_source_stays",
        |root| async move {
            let terminal = from_a_release(&root, By::Source);
            installs(&root.join("bin"), NEWER);
            assert!(!terminal.updates.sessions_move());
            assert!(!terminal.moves_on(&SessionId::new(STORED)).await);
            terminal.move_on(&SessionId::new(STORED));
            assert!(terminal.updates.moves().is_none());
            let check = terminal.updates.check().await;
            assert!(matches!(check, Ok(UpdateCheck::ByHand(_))), "{check:?}");
        },
    );
}
