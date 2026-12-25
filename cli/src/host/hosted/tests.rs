use std::path::Path;
use std::time::Duration;

use servo_agent_core::ProjectConfigPolicy;
use servo_agent_sdk::Placed;

use super::super::tests::{STORED, at_home, eventually, files, program, runs};
use super::*;
use crate::tests::store_session;

fn hosted(root: &Path) -> Hosted {
    let manager = Manager::with_policy(ProjectConfigPolicy::RequireTrust);
    let hosts = Hosts::new(root.join("home/.servo"), program(root));
    Hosted::new(Arc::new(manager), hosts)
}

fn new_in(root: &Path) -> CreateOpts {
    CreateOpts::none().with_cwd(root.join("project"))
}

fn stored(root: &Path, id: &str) -> ResumeOpts {
    ResumeOpts::new(ResumeTarget::Id(id.to_owned()), root.join("project"))
}

fn pid(root: &Path, id: &SessionId) -> Option<u32> {
    let record = files(root).find(id).expect("it can be read");
    record.map(|record| record.pid)
}

#[test]
fn a_session_that_is_closed_ends_with_its_host() {
    at_home(
        "host::hosted::tests::a_session_that_is_closed_ends_with_its_host",
        |root| async move {
            let sessions = hosted(&root);
            let session = sessions
                .create(new_in(&root))
                .await
                .expect("it opens")
                .session;
            let pid = pid(&root, &session.id()).expect("it has a host");
            let project = root.join("project").canonicalize().expect("a folder");
            assert_eq!(session.cwd(), Some(project));
            // It works where it was made, and is asked about that before the first prompt.
            assert!(matches!(
                sessions.before_first_send(&session).await,
                Ok(Placed::Kept { note: None })
            ));
            let holder = sessions.holder(&session.id()).await.expect("it is known");
            assert_eq!(holder, Some(pid));

            sessions
                .close(Arc::clone(&session), EndReason::Completed)
                .await
                .expect("it ends");
            assert!(session.activity().ended);
            eventually("the host is gone", || !runs(pid)).await;
            // One that has ended is closed already.
            sessions
                .close(session, EndReason::Completed)
                .await
                .expect("it is over");
        },
    );
}

#[test]
fn a_session_that_is_left_goes_on_and_is_joined_again() {
    at_home(
        "host::hosted::tests::a_session_that_is_left_goes_on_and_is_joined_again",
        |root| async move {
            store_session(
                &root,
                STORED,
                &root
                    .join("project")
                    .canonicalize()
                    .expect("a folder")
                    .to_string_lossy(),
            );
            let sessions = hosted(&root);
            // By the start of its ID, as a person types it.
            let opened = sessions
                .resume(stored(&root, &STORED[..8]))
                .await
                .expect("it opens");
            let id = opened.session.id();
            let host = pid(&root, &id).expect("it has a host");
            sessions
                .leave(opened.session, EndReason::Interrupted)
                .await
                .expect("it is left");
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(runs(host));

            let latest = ResumeOpts::new(ResumeTarget::Latest, root.join("project"));
            let again = sessions.resume(latest).await.expect("it is joined").session;
            assert_eq!(again.id(), id);
            assert_eq!(pid(&root, &id), Some(host));

            // Closing the first of two that show the same session would end the other.
            let refused = sessions.resume(stored(&root, STORED)).await.unwrap_err();
            assert!(matches!(refused, Error::Locked(_)), "{refused}");

            sessions
                .close(again, EndReason::Completed)
                .await
                .expect("it ends");
            eventually("the host is gone", || !runs(host)).await;
        },
    );
}

#[test]
fn a_session_that_is_not_there_is_no_session_to_open_or_close() {
    at_home(
        "host::hosted::tests::a_session_that_is_not_there_is_no_session_to_open_or_close",
        |root| async move {
            let sessions = hosted(&root);
            let absent = sessions.resume(stored(&root, STORED)).await.unwrap_err();
            assert!(
                matches!(&absent, Error::Invalid(why) if why == crate::manager::NO_SESSION),
                "{absent}"
            );

            let session = sessions
                .create(new_in(&root))
                .await
                .expect("it opens")
                .session;
            let host = pid(&root, &session.id());
            // The one another terminal opened is not this one's to end, whatever its ID.
            let refused = hosted(&root)
                .close(Arc::clone(&session), EndReason::Completed)
                .await;
            assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
            assert_eq!(pid(&root, &session.id()), host);
            sessions
                .close(session, EndReason::Completed)
                .await
                .expect("it ends");
        },
    );
}
