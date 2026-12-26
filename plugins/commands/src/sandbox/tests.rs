use servo_agent_sdk::PriceTable;

use super::*;
use crate::builtins;
use crate::testing::{Fake, Said, does_its_work, named};

/// `/sandbox` reports the posture the session was handed, including the
/// network allowlist and paths, and never changes anything.
#[tokio::test]
async fn sandbox_reports_the_sessions_posture() {
    let policy = servo_agent_sdk::NetworkPolicy::default()
        .with_mode(servo_agent_sdk::NetworkMode::Allowlist)
        .with_allow(vec![
            servo_agent_sdk::HostPort::parse("example.com:443").expect("rule"),
            servo_agent_sdk::HostPort::parse("shadowed.test:443").expect("rule"),
        ])
        .with_deny(vec![
            servo_agent_sdk::HostPort::parse("*.blocked.test").expect("rule"),
            servo_agent_sdk::HostPort::parse("shadowed.test").expect("rule"),
        ]);
    let posture = servo_agent_sdk::SandboxPosture::new(
        "macos".to_owned(),
        true,
        true,
        "macOS seatbelt: workspace, session, and temp writes only".to_owned(),
        Some(std::path::PathBuf::from("/work")),
        vec![std::path::PathBuf::from("/work")],
        vec![std::path::PathBuf::from("/home/me/.ssh")],
        policy,
        Some("127.0.0.1:4321".to_owned()),
        true,
        0,
    );
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "sandbox").expect("`/sandbox` is a command");
    command
        .run("", &surface, Fake::postured(posture))
        .await
        .expect("reporting posture is not an error");
    let said = surface.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("| Executor | `macos` |"), "{:?}", said[0]);
    assert!(said[0].contains("macOS seatbelt"), "{:?}", said[0]);
    assert!(said[0].contains("`allowlist`"), "{:?}", said[0]);
    assert!(said[0].contains("`example.com:443`"), "{:?}", said[0]);
    let allow_row = said[0]
        .lines()
        .find(|line| line.starts_with("| Allow |"))
        .expect("an allow row");
    assert!(!allow_row.contains("shadowed.test"), "{allow_row}");
    assert!(said[0].contains("`*.blocked.test`"), "{:?}", said[0]);
    assert!(said[0].contains("`/home/me/.ssh`"), "{:?}", said[0]);
    assert!(said[0].contains("127.0.0.1:4321"), "{:?}", said[0]);
    assert!(
        said[0].contains("Hosted commands") || said[0].contains("hosted"),
        "{:?}",
        said[0]
    );
}

#[test]
fn the_posture_names_how_many_escalations_were_granted() {
    let posture = servo_agent_sdk::SandboxPosture::new(
        "macos".to_owned(),
        true,
        true,
        String::new(),
        None,
        Vec::new(),
        Vec::new(),
        servo_agent_sdk::NetworkPolicy::default(),
        None,
        true,
        0,
    );

    assert!(
        posture_markdown(&posture, 2).contains("| Escalations granted | 2 (see `/permissions`) |")
    );
    assert!(!posture_markdown(&posture, 0).contains("Escalations"));
}

/// A session that was never handed a posture says so rather than inventing one.
#[tokio::test]
async fn sandbox_without_a_posture_says_so() {
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "sandbox").expect("`/sandbox` is a command");
    command
        .run("", &surface, Fake::ready())
        .await
        .expect("a missing posture is not an error");
    let said = surface.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("no sandbox posture"), "{:?}", said[0]);
}

/// That there is no posture is the answer to what was asked.
#[tokio::test]
async fn saying_that_there_is_no_posture_is_work_done() {
    let surface = Said::new();
    assert!(
        does_its_work("sandbox", "", &surface, Fake::ready()).await,
        "{:?}",
        surface.said()
    );
}
