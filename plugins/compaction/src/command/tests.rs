use super::*;
use crate::compact::fake::{Fake, Summarizer, conversation};

#[tokio::test]
async fn a_compaction_reports_what_it_replaced() {
    let session = Fake::new(conversation(), Summarizer::Answers("so far".to_owned()));
    let text = report(&*session).await.expect("compacts");
    assert!(text.starts_with("compacted 4 messages"), "{text}");
}

#[tokio::test]
async fn a_failure_says_so_and_that_nothing_changed() {
    let session = Fake::new(conversation(), Summarizer::Fails("no route".to_owned()));
    let text = report(&*session).await.expect_err("fails");
    assert!(
        text.contains("changed nothing") && text.contains("no route"),
        "{text}"
    );
    assert!(session.edits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_session_with_nothing_older_says_there_is_nothing_to_compact() {
    let mut info = conversation();
    info.entries.truncate(2);
    let session = Fake::new(info, Summarizer::Answers("x".to_owned()));
    assert!(
        report(&*session)
            .await
            .expect("nothing to do")
            .contains("nothing to compact")
    );
}

#[tokio::test]
async fn a_blocked_compaction_reports_the_block_reason_as_such() {
    let mut session = Fake::new(conversation(), Summarizer::Answers("so far".to_owned()));
    std::sync::Arc::get_mut(&mut session).unwrap().pre_verdict =
        servo_agent_sdk::HookOutcome::Block {
            reason: "freeze window".to_owned(),
        };

    let text = report(&*session).await.expect("blocked is not a failure");

    assert!(text.contains("freeze window"), "{text}");
    assert!(text.contains("blocked"), "{text}");
    assert!(!text.contains("failed"), "{text}");
    assert!(session.specs.lock().unwrap().is_empty());
    assert!(session.edits.lock().unwrap().is_empty());
}

#[test]
fn the_command_can_be_cancelled_while_it_waits_for_the_summarizer() {
    assert!(Compact.cancellable());
}

#[test]
fn the_command_is_named_compact_and_takes_no_arguments() {
    assert_eq!(Compact.name(), "compact");
    assert_eq!(Compact.usage(), "");
    assert!(!Compact.summary().is_empty() && !Compact.details().is_empty());
}
