use servo_agent_core::LockedDir;
use servo_agent_sdk::{SessionHandle, SessionRef as _};

use super::super::tests::{
    SOON, STORED, asked, at_home, effort, eventually, files, new_in, program, runs, scripted,
    stored,
};
use super::*;
use crate::tests::store_session;

fn hosts(root: &Path) -> Hosts {
    Hosts::new(root.join("home/.servo"), program(root))
}

/// Store a session in `root`'s home, and give a way to open it.
fn saved(root: &Path) -> Start {
    store_session(root, STORED, &root.join("project").to_string_lossy());
    asked(stored())
}

/// This process has the stored session, and is no host of it.
fn hold(root: &Path) -> LockedDir {
    let store = SessionStore::new(root.join("home/.servo"));
    store
        .lock_only(&SessionId::new(STORED))
        .expect("it is free")
}

fn pid(root: &Path, session: &dyn SessionHandle) -> u32 {
    let record = files(root).find(&session.id()).expect("it can be read");
    record.expect("it has a host").pid
}

async fn end(root: &Path, session: &RemoteSession) {
    let pid = pid(root, session);
    session.stop().await.expect("it ends");
    eventually("the host is gone", || !runs(pid)).await;
}

#[test]
fn a_session_that_has_a_host_is_joined_there() {
    at_home(
        "host::open::tests::a_session_that_has_a_host_is_joined_there",
        |root| async move {
            let hosts = hosts(&root);
            let start = asked(new_in(root.join("project")));
            let first = hosts.open(&start).await.expect("it opens");
            assert!(first.warnings.is_empty(), "{:?}", first.warnings);
            let first = first.session;
            let host = pid(&root, &*first);

            let mut again = asked(Asked::Stored {
                id: first.id(),
                model: None,
            });
            let second = hosts.open(&again).await.expect("it is joined");
            assert!(second.warnings.is_empty(), "{:?}", second.warnings);
            let second = second.session;
            assert_eq!(pid(&root, &*second), host);
            // Nobody asked for its end, so it does not end with who opened it.
            drop(first);
            assert!(!second.activity().ended);

            // What a command line says is of the start of a session, except for the model
            // and how much it thinks.
            again.session = Asked::Stored {
                id: second.id(),
                model: Some("mock/other".to_owned()),
            };
            again.effort = effort("low");
            again.permissions = Some(servo_agent_sdk::PermissionMode::Manual);
            let third = hosts.open(&again).await.expect("it is joined");
            let (third, warnings) = (third.session, third.warnings);
            assert_eq!(third.model(), "mock/other");
            assert_eq!(third.reasoning().effort.as_deref(), Some("low"));
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(warnings[0].message.contains("runs already"), "{warnings:?}");
            end(&root, &third).await;
        },
    );
}

/// Each finds no host and starts one, and only one of those gets the session.
#[test]
fn two_who_open_a_session_at_once_share_one_host() {
    at_home(
        "host::open::tests::two_who_open_a_session_at_once_share_one_host",
        |root| async move {
            let start = saved(&root);
            let (one, other) = (hosts(&root), hosts(&root));
            let (one, other) = tokio::join!(one.open(&start), other.open(&start));
            let one = one.expect("it opens").session;
            let other = other.expect("it opens").session;
            assert_eq!(files(&root).list().expect("read").hosts.len(), 1);
            end(&root, &one).await;
            assert!(other.activity().ended);
        },
    );
}

/// The system can take longer to let a program run for the first time than a session is
/// waited for, and another one that starts it has the session by then.
#[test]
fn a_session_is_waited_for_after_a_host_that_was_slow_to_run() {
    at_home(
        "host::open::tests::a_session_is_waited_for_after_a_host_that_was_slow_to_run",
        |root| async move {
            let start = saved(&root);
            let host = std::fs::read_to_string(program(&root)).expect("a script");
            let host = host.trim_start_matches("#!/bin/sh\n");
            let ran = root.join("ran");
            let slow = format!("[ -e '{0}' ] || {{ sleep 4; touch '{0}'; }}", ran.display());
            let mut hosts = Hosts::new(
                root.join("home/.servo"),
                scripted(&root, &format!("{slow}\n{host}")),
            );
            hosts.patience = Duration::from_secs(3);
            let held = hold(&root);
            let freed = async {
                while !ran.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                drop(held);
            };
            let (opened, ()) = tokio::join!(hosts.open(&start), freed);
            end(&root, &opened.expect("it is free now").session).await;
        },
    );
}

#[test]
fn a_session_that_another_process_has_is_waited_for_and_then_given_up() {
    at_home(
        "host::open::tests::a_session_that_another_process_has_is_waited_for_and_then_given_up",
        |root| async move {
            let start = saved(&root);
            let mut hosts = hosts(&root);
            let held = hold(&root);

            hosts.patience = Duration::from_millis(500);
            let refused = hosts.open(&start).await.unwrap_err();
            let Error::Locked(refused) = refused else {
                panic!("it is held: {refused}");
            };
            assert!(
                refused.contains(&std::process::id().to_string()),
                "{refused}"
            );
            assert!(files(&root).list().expect("read").hosts.is_empty());

            hosts.patience = SOON;
            let freed = async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                drop(held);
            };
            let (opened, ()) = tokio::join!(hosts.open(&start), freed);
            end(&root, &opened.expect("it is free now").session).await;
        },
    );
}

/// A host that is on its way out still has its file and the session for a moment.
#[test]
fn a_host_that_ends_is_waited_for() {
    at_home(
        "host::open::tests::a_host_that_ends_is_waited_for",
        |root| async move {
            let start = saved(&root);
            let opened = hosts(&root).open(&start).await.expect("it opens").session;
            let mut record = files(&root)
                .find(&opened.id())
                .expect("read")
                .expect("a host");
            end(&root, &opened).await;

            for state in [HostState::Ending, HostState::Idle] {
                let held = hold(&root);
                // The socket goes first, so nobody can be reached there.
                record.state = state;
                record.pid = std::process::id();
                let file = files(&root).publish(&record).expect("published");
                let gone = async {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    file.remove().expect("removed");
                    drop(held);
                };
                let hosts = hosts(&root);
                let (opened, ()) = tokio::join!(hosts.open(&start), gone);
                let opened = opened.expect("another host has it").session;
                assert_ne!(pid(&root, &*opened), std::process::id());
                end(&root, &opened).await;
            }
        },
    );
}

#[test]
fn a_session_that_cannot_be_opened_says_why() {
    at_home(
        "host::open::tests::a_session_that_cannot_be_opened_says_why",
        |root| async move {
            let mut start = asked(new_in(root.join("project")));
            let absent = Hosts::new(root.join("home/.servo"), root.join("no/servo"));
            let absent = absent.open(&start).await.unwrap_err();
            assert!(absent.to_string().contains("no/servo"), "{absent}");

            start.session = Asked::New {
                cwd: Some(root.join("project")),
                model: Some("nobody/knows".to_owned()),
                worktree: servo_agent_sdk::WorktreeChoice::Off,
                unsaved: false,
            };
            let refused = hosts(&root).open(&start).await.unwrap_err().to_string();
            // Its own words, with what to do about it.
            assert!(
                refused.contains("nobody") && refused.contains('('),
                "{refused}"
            );
        },
    );
}
