use serde_json::{Value, json};
use servo_agent_plugin_sdk::RunningState;

use super::*;
use crate::far::opening::tests::far;
use crate::far::tests::There;

fn row(id: &str, at: &str) -> Value {
    json!({
        "id": id, "cwd": "/app", "title": id, "created_at": at, "updated_at": at, "model": "m",
        "provider": "p", "api": "messages", "depth": 0, "status": "idle",
        "servo_version": "1.2.3", "root": "/app",
    })
}

#[tokio::test]
async fn both_lists_there_are_one_here() {
    let (link, mut mini) = There::greeted("").await;
    let far = far(link);
    let answers = async {
        let asked = mini.hears("sessions.list").await;
        let mut first = row("s3", "2026-12-30T12:00:00Z");
        first["ended"] = json!({"at": "2026-12-30T12:00:00Z", "kind": "error", "line": "It broke"});
        let page = json!({"sessions": [first], "more": true});
        mini.answers(&asked, page).await;
        let asked = mini.hears("sessions.list").await;
        assert_eq!(asked["params"]["after"], "s3");
        let mut last = row("s1", "2026-12-30T10:00:00Z");
        last["kept"] = json!(true);
        let page = json!({"sessions": [last], "more": false});
        mini.answers(&asked, page).await;
        let asked = mini.hears("sessions.list").await;
        assert_eq!(asked["params"]["archived"], true);
        let mut old = row("s2", "2026-12-30T11:00:00Z");
        old["archived"] = json!(true);
        let page = json!({"sessions": [old], "more": false});
        mini.answers(&asked, page).await;
    };
    let (stored, ()) = tokio::join!(far.stored(), answers);
    let stored = stored.expect("it is read");
    let ids: Vec<&str> = stored
        .listing
        .entries
        .iter()
        .map(|it| it.id.as_str())
        .collect();
    assert_eq!(ids, ["s3", "s2", "s1"]);
    assert_eq!(stored.archived, [SessionId::new("s2")]);
    assert_eq!(stored.kept, [SessionId::new("s1")]);
    let [(id, ended)] = &stored.ended[..] else {
        panic!("one has ended")
    };
    assert_eq!((id.as_str(), &*ended.line), ("s3", "It broke"));
    assert_eq!(ended.kind, AttentionKind::Error);
    assert_eq!(stored.roots.expect("they are known").len(), 3);
}

#[tokio::test]
async fn one_that_does_not_run_is_shown_without_starting_it() {
    let (link, mut mini) = There::greeted("").await;
    let far = far(link);
    let answers = async {
        let asked = mini.hears("sessions.watch").await;
        let running = json!({"sessions": [{
            "id": "s2", "cwd": "/app", "title": "Two",
            "running": {"state": "needs_you", "since": "2026-12-30T12:00:00Z", "line": "Push?",
                "agents": 1, "surfaces": 0, "attended": false},
        }]});
        mini.answers(&asked, running.clone()).await;
        let asked = mini.hears("sessions.watch").await;
        mini.answers(&asked, running).await;
        let asked = mini.hears("sessions.events").await;
        assert_eq!(asked["params"], json!({"id": "s1"}));
        mini.answers(&asked, json!({"events": [], "more": false}))
            .await;
        let asked = mini.hears("sessions.events").await;
        assert_eq!(asked["params"], json!({"id": "s1", "around": 7}));
        mini.answers(&asked, json!({"events": [], "more": false}))
            .await;
    };
    let id = SessionId::new("s1");
    let asks = async {
        let running = far.running().await.expect("read");
        assert_eq!(running[0].state, RunningState::NeedsYou);
        assert_eq!(
            (running[0].line.as_deref(), running[0].agents),
            (Some("Push?"), 1)
        );
        assert!(matches!(far.preview(&id).await, Ok(Preview::Stored(_))));
        far.around(&id, 7).await.expect("read");
    };
    tokio::join!(asks, answers);
}

#[tokio::test]
async fn what_is_done_to_a_session_is_done_there() {
    let (link, mut mini) = There::greeted("").await;
    let far = far(link);
    let answers = async {
        for (method, params, answer) in [
            ("sessions.seen", json!({"id": "s1"}), json!({})),
            (
                "sessions.rename",
                json!({"id": "s1", "name": "Shed"}),
                json!({"title": "Shed"}),
            ),
            (
                "sessions.archive",
                json!({"id": "s1", "archived": true}),
                json!({"changed": true}),
            ),
            (
                "sessions.archive",
                json!({"id": "s1", "archived": true}),
                json!({"changed": false}),
            ),
            (
                "sessions.keep",
                json!({"id": "s1", "kept": false}),
                json!({"changed": false}),
            ),
            (
                "sessions.export",
                json!({"id": "s1", "format": "markdown", "out": "shed.md"}),
                json!({"path": "/mini/.servo/exports/shed.md", "bytes": 4}),
            ),
            ("sessions.stop", json!({"id": "s1"}), json!({})),
        ] {
            let asked = mini.hears(method).await;
            assert_eq!(asked["params"], params, "{method}");
            mini.answers(&asked, answer).await;
        }
    };
    let id = SessionId::new("s1");
    let asks = async {
        far.mark_seen(&id).await.expect("done");
        assert_eq!(far.rename(&id, "Shed").await.expect("done"), "Shed");
        assert!(far.archive(&id, true).await.expect("done"));
        assert!(!far.archive(&id, true).await.expect("it was already"));
        assert!(!far.keep(&id, false).await.expect("it was already"));
        let named = ExportRequest::new().with_file(Some("shed.md".into()));
        let path = far.export(&id, named).await.expect("done");
        assert_eq!(path, PathBuf::from("/mini/.servo/exports/shed.md"));
        far.stop(&id).await.expect("done");
    };
    tokio::join!(asks, answers);
}

#[tokio::test]
async fn a_search_gives_what_was_found_and_what_could_not_be_read() {
    let (link, mut mini) = There::greeted("").await;
    let far = far(link);
    let answers = async {
        let asked = mini.hears("sessions.search").await;
        assert_eq!(asked["params"]["project"], "/app");
        let mut found = row("s1", "2026-12-30T10:00:00Z");
        found["archived"] = json!(true);
        let line = json!({"session": "s1", "seq": 4, "at": "2026-12-30T10:00:00Z",
            "kind": "prompt", "text": "tidy the shed"});
        let found = json!({"sessions": [{"session": found, "matches": [line], "more": 2}],
            "skipped": [{"id": "s9", "why": "it is newer"}]});
        mini.answers(&asked, found).await;
    };
    let query = SessionQuery::new("shed").with_project(Some("/app".into()));
    let (found, ()) = tokio::join!(far.search(query), answers);
    let items: Vec<_> = futures::StreamExt::collect(found.expect("it is searched")).await;
    let [Ok(SearchItem::Found(found)), Ok(SearchItem::Unread(_))] = &items[..] else {
        panic!("one is found and one is not read: {}", items.len())
    };
    assert!(found.archived);
    assert_eq!((found.matches[0].seq, found.more), (4, 2));
}
