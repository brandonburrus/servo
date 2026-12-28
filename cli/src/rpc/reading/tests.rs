use std::io::Write as _;

use servo_agent_core::EVENTS_FILE;
use servo_agent_sdk::view::{BlockId, BlocksFrom, ReadBlocks};

use super::*;
use crate::tests::store_session;

fn read(id: &str, from: BlocksFrom) -> ReadSession {
    ReadSession::new(SessionId::new(id), ReadBlocks::new(from))
}

#[tokio::test]
async fn a_stored_session_is_read_again_only_when_it_went_on() {
    let root = tempfile::tempdir().expect("a folder");
    let home = root.path().join("home/.servo");
    store_session(root.path(), "one", "/work");
    let reading = Reading::new(&home);
    let page = reading.page(read("one", BlocksFrom::Newest)).await;
    let page = page.expect("it is read");
    let lines: Vec<_> = page.blocks.iter().map(|block| &*block.text).collect();
    assert_eq!(lines, ["tidy the shed", "The turn ended"]);
    assert!(!page.older && !page.newer);

    let kept = |at: usize| {
        let kept = reading.kept.lock().expect("no test poisons it");
        (kept.len(), Arc::as_ptr(&kept[at].conversation))
    };
    let first = kept(0);
    let before = BlocksFrom::Before(BlockId::new(4, 0));
    let page = reading.page(read("one", before)).await.expect("read");
    assert_eq!((page.blocks.len(), page.newer), (1, true));
    assert_eq!(kept(0), first, "nothing was written, so it is the same");

    let log = home.join("sessions/one").join(EVENTS_FILE);
    let log = std::fs::OpenOptions::new().append(true).open(log);
    let more = r#"{"seq":5,"ts":"2026-12-18T10:00:00.000Z","type":"user.message","msg_id":"m","content":[{"type":"text","text":"and the attic"}]}"#;
    writeln!(log.expect("it is there"), "{more}").expect("written");
    let page = reading.page(read("one", BlocksFrom::Newest)).await;
    assert_eq!(page.expect("read").blocks.len(), 3);

    for id in ["a", "b", "c", "d"] {
        store_session(root.path(), id, "/work");
        let page = reading.page(read(id, BlocksFrom::Newest)).await;
        assert_eq!(page.expect("read").blocks.len(), 2);
    }
    let kept = reading.kept.lock().expect("no test poisons it");
    let kept: Vec<_> = kept.iter().map(|it| it.id.as_str()).collect();
    assert_eq!(kept, ["a", "b", "c", "d"], "the oldest is let go of");
}

#[tokio::test]
async fn what_is_not_there_is_refused() {
    let root = tempfile::tempdir().expect("a folder");
    let reading = Reading::new(&root.path().join("home/.servo"));
    let missing = reading.page(read("one", BlocksFrom::Newest)).await;
    assert!(missing.is_err());
    let mut both = read("one", BlocksFrom::Before(BlockId::new(4, 0)));
    both.blocks.after = Some(BlockId::new(1, 0));
    let refused = reading.page(both).await.expect_err("it names two");
    assert!(refused.to_string().contains("one block"), "{refused}");
}
