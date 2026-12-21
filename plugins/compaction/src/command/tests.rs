use super::*;
use crate::compact::fake::{Fake, Summarizer, conversation};

#[tokio::test]
async fn a_compaction_reports_what_it_replaced() {
    let session = Fake::new(conversation(), Summarizer::Answers("so far".to_owned()));
    let text = report(&*session).await;
    assert!(text.starts_with("compacted 4 messages"), "{text}");
}

#[tokio::test]
async fn a_failure_says_so_and_that_nothing_changed() {
    let session = Fake::new(conversation(), Summarizer::Fails("no route".to_owned()));
    let text = report(&*session).await;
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
    assert!(report(&*session).await.contains("nothing to compact"));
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
