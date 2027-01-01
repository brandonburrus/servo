//! What a session and its agents ask while nobody is at a terminal of theirs.

use servo_agent_core::{OnAskDetached, PermissionsConfig, RedactionBoundary};
use servo_agent_plugin_sdk::{ApprovalBy, PermissionAnswer, PermissionDecision, PermissionMode};

use super::agents::Tree;
use super::environment::greets;
use super::permissions::asking;
use super::*;

const NOBODY: &str = "nobody is there to answer";
/// The same for the model, which is told what the command needed.
const NOBODY_GIVES: &str = "and nobody is there to give it";

impl Host {
    /// Have a question wait for a terminal as `wanted`.
    fn attended(&self, wanted: OnAskDetached) {
        let attendance = self.server.attendance();
        self.closer().attended_by(attendance, move || wanted);
    }

    /// Wait until no terminal is there any more.
    async fn left_alone(&self) {
        let mut attendance = self.server.attendance();
        let alone = attendance.wait_for(|now| now.surfaces == 0);
        soon("nobody is there", alone).await.expect("it is counted");
    }
}

fn answers(events: &[Event]) -> Vec<(PermissionDecision, ApprovalBy, Option<String>)> {
    let answers = events.iter().filter_map(|event| match &event.payload {
        EventPayload::PermissionResolved {
            answer, by, reason, ..
        } => Some((*answer, *by, reason.clone())),
        _ => None,
    });
    answers.collect()
}

fn refused() -> (PermissionDecision, ApprovalBy, Option<String>) {
    let why = Some(NOBODY.to_owned());
    (PermissionDecision::Deny, ApprovalBy::Policy, why)
}

/// The turn goes on without the person, who finds what became of it when they come back.
#[tokio::test]
async fn a_question_does_not_outlast_the_last_terminal_when_the_user_wants_that() {
    let host = asking(None);
    host.attended(OnAskDetached::Refuse);
    let (mut one, two) = (host.join().await, host.join().await);
    one.open().await;
    one.send("go").await;
    host.model.run(0, "touch open").await;
    one.asked().await;

    // Another terminal still shows it.
    drop(two);
    let answers = || answers(&host.sink.committed());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(answers(), [], "somebody is there");

    // A script answers nothing.
    let _script = greets(&host, ClientKind::Script, None).await;
    drop(one);
    host.model.run(1, "touch later").await;
    host.model.reply(2).await;
    assert_eq!(answers(), [refused(), refused()]);
    let told = format!("{:?}", host.model.seen.lock().unwrap()[2].messages);
    for name in ["open", "later"] {
        assert!(!host.made(name));
        let said = format!("`touch {name}` needs the user's permission");
        assert!(told.contains(&said), "{told}");
    }
    assert_eq!(told.matches(NOBODY_GIVES).count(), 2, "{told}");

    let mut back = host.join().await;
    back.open().await;
    host.model.run(2, "touch made").await;
    let id = back.asked().await;
    let answer = back.answer(&id, PermissionAnswer::Once).await;
    answer.expect("somebody is there again");
    host.model.reply(3).await;
    assert!(host.made("made"));
}

/// The session above it asks for an agent, so it is the terminals of that one that count.
#[tokio::test]
async fn what_an_agent_asks_waits_as_long_as_what_the_session_asks() {
    let permissions = PermissionsConfig {
        mode: PermissionMode::Manual,
        read_only_commands: false,
        ..PermissionsConfig::default()
    };
    let tree = Tree::keeping(RedactionBoundary::default(), Some(&permissions), None);
    let time = Duration::from_millis(300);
    tree.host.attended(OnAskDetached::After(time));
    let mut one = tree.host.join().await;
    one.open().await;
    let agent = tree.agent("tidy up", 0).await;
    agent.model.run(0, "touch made").await;
    one.asked().await;
    drop(one);
    tree.host.left_alone().await;
    let alone = std::time::Instant::now();
    agent.model.reply(1).await;
    assert!(alone.elapsed() > time / 2, "{:?}", alone.elapsed());
    assert_eq!(answers(&tree.top.committed()), [refused()]);
    let told = format!("{:?}", agent.model.seen.lock().unwrap()[1].messages);
    assert!(told.contains(NOBODY_GIVES), "{told}");
}
