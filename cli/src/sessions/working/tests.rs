use servo_agent_core::NewSession;
use servo_agent_core::host::HostState;

use super::*;
use crate::sessions::running::tests::host;

/// A session has no message for as long as nobody wrote one, and is in no listing until then.
#[test]
fn a_session_without_a_message_counts_as_one_that_works_there() {
    let home = tempfile::tempdir().expect("a folder");
    let store = SessionStore::new(home.path());
    let new = NewSession {
        cwd: "/trees/fix".to_owned(),
        model: "m".to_owned(),
        provider: "local".to_owned(),
        api: "chat_completions".to_owned(),
        servo_version: "0.1.0".to_owned(),
    };
    let open = store.create(new).expect("a session");
    let id = open.meta().id;
    let record = HostRecord {
        cwd: PathBuf::from("/trees/fix/src"),
        ..host(id.as_str(), HostState::Idle)
    };
    let files = HostFiles::new(home.path());
    let _runs = files.publish(&record).expect("its file");

    let working = Working::read(&store, &[]).expect("read");
    let place = Path::new("/trees/fix");
    let held = working.sure_holder(&store, place).expect("known");
    assert_eq!(held, Some((id.clone(), std::process::id())));
    assert!(working.needs(place) && working.may_be_in(place));
    let other = Path::new("/trees/other");
    assert_eq!(working.sure_holder(&store, other).expect("known"), None);
    assert!(!working.needs(other) && !working.may_be_in(other));

    let besides = Working::read(&store, &[id]).expect("read");
    assert!(!besides.needs(place) && !besides.may_be_in(place));
}

/// One that says it in a way this build doesn't read can work anywhere.
#[test]
fn a_running_session_that_cannot_be_read_may_work_anywhere() {
    let home = tempfile::tempdir().expect("a folder");
    let store = SessionStore::new(home.path());
    let working = Working {
        has_unknown: true,
        ..Working::read(&store, &[]).expect("read")
    };
    let place = Path::new("/trees/fix");
    assert!(working.needs(place) && working.may_be_in(place));
    assert_eq!(working.holder(&store, place).expect("read"), None);
    assert!(working.sure_holder(&store, place).is_err());
}
