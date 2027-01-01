use servo_agent_core::SessionStore;
use servo_agent_plugin_sdk::{
    AttentionKind, Ended, Input, NewSession, Preview, RunningState, SessionLibrary as _, UsageNews,
    UsageQuery, WatchFrom,
};

use super::*;

fn ended(at: &str) -> Ended {
    Ended::new(at, AttentionKind::Finished, "Built the docs")
}

#[test]
fn a_session_is_listed_named_and_stopped_wherever_it_runs() {
    at_home(
        "host::hosted::tests::library::a_session_is_listed_named_and_stopped_wherever_it_runs",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let sessions = hosted(&root);
            let opened = sessions.create(new_in(&root)).await.expect("it opens");
            // Nobody has written in it, so there is nothing to go to.
            assert_eq!(sessions.library.running().await.expect("read"), []);
            let ended = sessions.close(opened.session, EndReason::Completed);
            ended.await.expect("it ends");

            let opened = sessions.resume(stored(&root, STORED)).await;
            // Held, so that it is open here while it is named and stopped.
            let session = opened.expect("it opens").session;
            let id = session.id();

            let named = sessions.library.rename(&id, " Fix the docs ").await;
            assert_eq!(named.expect("it takes a name"), "Fix the docs");
            let mut listed = Vec::new();
            for _ in 0..100 {
                listed = sessions.library.running().await.expect("read");
                if listed[0].title.as_deref() == Some("Fix the docs") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].id, id);
            assert_eq!(listed[0].title.as_deref(), Some("Fix the docs"));
            assert_eq!(listed[0].state, RunningState::Idle);

            let pid = pid(&root, &id).expect("it has a host");
            sessions.library.stop(&id).await.expect("it ends");
            eventually("the host is gone", || !runs(pid)).await;
            assert_eq!(sessions.library.running().await.expect("read"), []);
            sessions
                .library
                .stop(&id)
                .await
                .expect("one that is over is fine");
        },
    );
}

#[test]
fn a_stored_session_says_what_it_came_to_until_it_is_seen() {
    at_home(
        "host::hosted::tests::library::a_stored_session_says_what_it_came_to_until_it_is_seen",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let sessions = hosted(&root);
            let id = SessionId::from(STORED);
            let store = SessionStore::new(root.join("home/.servo"));
            let now = servo_agent_core::rfc3339_millis(std::time::SystemTime::now());
            store.note_ended(&id, &ended(&now)).expect("kept");
            let list = sessions.library.stored().await.expect("read");
            assert!(list.listing.entries.iter().any(|meta| meta.id == id));
            assert_eq!(list.ended, [(id.clone(), ended(&now))]);

            let name = sessions
                .library
                .rename(&id, "Docs")
                .await
                .expect("it takes a name");
            assert_eq!(name, "Docs");
            sessions.library.mark_seen(&id).await.expect("marked");
            assert_eq!(sessions.library.stored().await.expect("read").ended, []);

            // To open one is to see it.
            tokio::time::sleep(Duration::from_millis(5)).await;
            let later = servo_agent_core::rfc3339_millis(std::time::SystemTime::now());
            store.note_ended(&id, &ended(&later)).expect("kept");
            assert_eq!(store.unseen(&id), Some(ended(&later)));
            tokio::time::sleep(Duration::from_millis(5)).await;
            let opened = sessions.resume(stored(&root, STORED)).await;
            let session = opened.expect("it opens").session;
            assert_eq!(store.unseen(&id), None);
            sessions
                .close(session, EndReason::Completed)
                .await
                .expect("it ends");
        },
    );
}

#[test]
fn a_session_is_archived_until_it_is_opened() {
    at_home(
        "host::hosted::tests::library::a_session_is_archived_until_it_is_opened",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let sessions = hosted(&root);
            let id = SessionId::from(STORED);
            let store = SessionStore::new(root.join("home/.servo"));
            servo_agent_core::storage::keep(&store, &id, true).expect("kept");
            let list = sessions.library.stored().await.expect("read");
            assert_eq!((list.archived, list.kept), (vec![], vec![id.clone()]));

            assert!(sessions.library.archive(&id, true).await.expect("archived"));
            assert!(
                !sessions
                    .library
                    .archive(&id, true)
                    .await
                    .expect("it is already")
            );
            let list = sessions.library.stored().await.expect("read");
            assert_eq!(list.archived, std::slice::from_ref(&id));
            assert_eq!(list.listing.entries.len(), 1, "it is told of all the same");

            let opened = sessions.resume(stored(&root, STORED)).await;
            let session = opened.expect("it opens").session;
            eventually("it is back", || {
                let listed = store.list(None).expect("a listing").entries;
                let marks = servo_agent_core::storage::marks(&store, &listed);
                marks.archived.is_empty()
            })
            .await;
            let refused = sessions
                .library
                .archive(&id, true)
                .await
                .expect_err("it runs");
            assert!(refused.to_string().contains("is open"), "{refused}");
            let ended = sessions.close(session, EndReason::Completed);
            ended.await.expect("it ends");
        },
    );
}

#[test]
fn a_session_is_looked_at_and_nobody_is_there() {
    at_home(
        "host::hosted::tests::library::a_session_is_looked_at_and_nobody_is_there",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let sessions = hosted(&root);
            let id = SessionId::from(STORED);
            let looked = sessions.library.preview(&id).await.expect("it can be read");
            let Preview::Stored(page) = &looked else {
                panic!("nothing runs it: {looked:?}");
            };
            assert!(!page.events.is_empty() && !page.more, "{page:?}");
            assert_eq!(pid(&root, &id), None, "none was started for that");
            let nowhere = sessions.library.preview(&SessionId::new("not-there")).await;
            nowhere.expect_err("there is none");

            let opened = sessions.resume(stored(&root, STORED)).await;
            let open = opened.expect("it opens").session;
            let looked = sessions.library.preview(&id).await.expect("it answers");
            let Preview::Running(session) = &looked else {
                panic!("it runs: {looked:?}");
            };
            assert_eq!(session.id(), id);
            assert_eq!(open.activity().surfaces, Some(1));
            session
                .watch(WatchFrom::Newest(1))
                .await
                .expect("it is told");
            drop(looked);
            sessions
                .close(open, EndReason::Completed)
                .await
                .expect("it ends");
        },
    );
}

#[test]
fn a_message_starts_a_session_that_does_not_run() {
    at_home(
        "host::hosted::tests::library::a_message_starts_a_session_that_does_not_run",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let sessions = hosted(&root);
            let id = SessionId::from(STORED);
            let sent = sessions.library.send(&id, Input::new("go on")).await;
            sent.expect("it is taken");
            let host = pid(&root, &id).expect("it has a host");
            let sent = sessions.library.send(&id, Input::new("and then")).await;
            sent.expect("it is taken too");
            assert_eq!(pid(&root, &id), Some(host), "by the same one");
            sessions.library.stop(&id).await.expect("it ends");
        },
    );
}

/// It has the config and the trust of its own folder, and nobody is there for it.
#[test]
fn a_task_starts_a_session_in_a_folder_with_nobody_there() {
    at_home(
        "host::hosted::tests::library::a_task_starts_a_session_in_a_folder_with_nobody_there",
        |root| async move {
            let folder = root.join("elsewhere");
            std::fs::create_dir_all(&folder).expect("a folder");
            let sessions = hosted(&root);
            let id = sessions
                .library
                .start(NewSession::default().with_cwd(&folder), "write it")
                .await
                .expect("it begins");
            let store = SessionStore::new(root.join("home/.servo"));
            assert_eq!(
                store.cwd_of(&id),
                Some(folder.canonicalize().expect("a path"))
            );
            let Preview::Running(session) =
                sessions.library.preview(&id).await.expect("it answers")
            else {
                panic!("it runs");
            };
            assert_eq!(session.activity().surfaces, Some(0));
            drop(session);
            sessions.library.stop(&id).await.expect("it ends");

            let nowhere = root.join("nowhere");
            let refused = sessions
                .library
                .start(NewSession::default().with_cwd(nowhere), "write it")
                .await;
            refused.expect_err("there is no such folder");
        },
    );
}

#[test]
fn what_sessions_used_is_added_up_unless_the_plugin_is_off() {
    at_home(
        "host::hosted::tests::library::what_sessions_used_is_added_up_unless_the_plugin_is_off",
        |root| async move {
            use futures::StreamExt as _;
            let project = root.join("project");
            store_session(&root, STORED, &project.to_string_lossy());
            let sessions = hosted(&root);
            for query in [
                UsageQuery::new(),
                UsageQuery::new().with_project(Some(project.clone())),
            ] {
                let news = sessions.library.usage(query).await.expect("it is read");
                let news: Vec<_> = news.collect().await;
                let Some(Ok(UsageNews::Report(report))) = news.last() else {
                    panic!("a report comes last: {news:?}");
                };
                assert_eq!(report.sessions, 1);
            }

            let config = root.join("home/.servo/config.json");
            std::fs::write(&config, r#"{"budgeting": {"disabled": true}}"#).expect("written");
            let news = sessions
                .library
                .usage(UsageQuery::new())
                .await
                .expect("it is asked");
            let news: Vec<_> = news.collect().await;
            let [Err(error)] = news.as_slice() else {
                panic!("it is refused: {news:?}");
            };
            let said = error.to_string();
            assert!(said.contains("the budgeting plugin is off"), "{said}");
        },
    );
}
