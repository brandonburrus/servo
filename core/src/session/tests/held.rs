//! A session that another one wrote to, which is held to the limits of both until the owner
//! writes.

use super::hook_texts::resumed;
use super::*;
use crate::PermissionsConfig;
use crate::permissions::Permissions;
use crate::steer::Accepted;
use servo_agent_plugin_sdk::{
    AutomationRun, Input, PermissionMode, RunTerms, SessionEnd, SessionLimits, WakeTrigger,
};

fn replies<const N: usize>() -> Arc<Plays> {
    Plays::new([(); N].map(|()| saying("done", FinishReason::STOP)))
}

fn hold(session: &Session) {
    let limits = SessionLimits::new(PermissionMode::Auto, "/w").with_offline(true);
    session
        .permissions
        .hold_to_sender("01J0000000000000000000000B".into(), None, limits)
        .expect("held");
    session.settle_network();
}

async fn owner_says(session: &mut Session, text: &str) {
    let message = Accepted::from_owner(Input::new(text));
    let cancel = CancellationToken::new();
    let sent = session.send_accepted("turn_x".into(), message, None, &cancel);
    sent.await.expect("read");
}

#[tokio::test]
async fn the_task_of_an_automation_does_not_end_the_limits_of_another_session() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().to_owned();
    let model = replies::<2>();
    let mut session = resumed(&cwd, &model, Vec::new(), Vec::new());
    session.set_permissions(Arc::new(Permissions::new(&PermissionsConfig::default())));
    let place = crate::Place::default();
    session.join(place.clone());
    let offline = || place.offline.load(Ordering::SeqCst);
    hold(&session);
    assert!(offline());

    let terms = RunTerms::default().with_automation(Some(AutomationRun::new("nightly")));
    session.begin_run(terms).expect("it begins");
    assert!(offline(), "a run with the network does not give it back");
    owner_says(&mut session, "do the nightly work").await;
    assert!(session.permissions.is_held() && offline());

    owner_says(&mut session, "go on").await;
    assert!(!session.permissions.is_held() && !offline());
}

/// So nothing it says gets into memory as the owner's, as with a message.
#[tokio::test]
async fn a_turn_with_the_last_reply_of_another_session_is_not_the_owners_work() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().to_owned();
    let mut session = resumed(&cwd, &replies::<1>(), Vec::new(), Vec::new());
    let place = crate::Place::default();
    session.join(place.clone());
    let trigger = WakeTrigger::Session {
        id: "01J0000000000000000000000B".into(),
        title: None,
        how: SessionEnd::Finished,
    };
    let cancel = CancellationToken::new();
    let _ = session
        .send_developer_as("turn_a".into(), "It is done.", Some(trigger), &cancel)
        .await;
    assert!(place.outside.load(Ordering::SeqCst));
}
