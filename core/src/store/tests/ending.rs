use std::time::{Duration, SystemTime};

use servo_agent_plugin_sdk::{AttentionKind, Ended};

use super::*;
use crate::clock::rfc3339_millis;

/// A session that something holds, as a host does while a surface says what was seen.
fn held(store: &SessionStore) -> (OpenSession, SessionId) {
    let open = store.create(new_session("/work")).expect("a session");
    let id = open.meta().id;
    (open, id)
}

/// The time `ago`, as the files have it.
fn before(ago: Duration) -> String {
    rfc3339_millis(SystemTime::now() - ago)
}

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[test]
fn how_work_ended_is_there_until_it_was_seen() {
    let home = tempfile::tempdir().expect("a home");
    let store = SessionStore::new(home.path());
    let (_held, id) = held(&store);
    assert_eq!(store.unseen(&id), None);

    // Seen before that, it is still news.
    store.mark_seen(&id).expect("seen");
    let at = rfc3339_millis(SystemTime::now() + Duration::from_secs(1));
    let ended = Ended::new(at, AttentionKind::Finished, "Built\u{1b}[31m the\ndocs");
    store.note_ended(&id, &ended).expect("kept");
    let found = store.unseen(&id).expect("it is there");
    assert_eq!((found.at, found.kind), (ended.at, ended.kind));
    assert!(!found.line.contains(['\u{1b}', '\n']), "{:?}", found.line);

    let ended = Ended::new(before(DAY), AttentionKind::Error, "Refused");
    store.note_ended(&id, &ended).expect("kept");
    assert_eq!(store.unseen(&id), None, "it was seen after that");
}

#[test]
fn what_ended_a_week_ago_is_not_shown_any_more() {
    let home = tempfile::tempdir().expect("a home");
    let store = SessionStore::new(home.path());
    let (_held, id) = held(&store);
    let note = |days: u32| {
        let ended = Ended::new(before(DAY * days), AttentionKind::Finished, "");
        store.note_ended(&id, &ended).expect("kept");
        store.unseen(&id).is_some()
    };
    assert!(note(6));
    assert!(!note(8));
}

#[test]
fn a_file_that_is_not_understood_says_nothing() {
    let home = tempfile::tempdir().expect("a home");
    let store = SessionStore::new(home.path());
    let (_held, id) = held(&store);
    let path = store.dir(&id).expect("plain").join(ENDED_FILE);
    let at = before(DAY);
    for content in [
        "not json".to_owned(),
        format!(r#"{{"schema":2,"at":"{at}","kind":"finished","line":""}}"#),
        format!(r#"{{"schema":1,"at":"{at}","kind":"exploded","line":""}}"#),
    ] {
        fs::write(&path, content).expect("written");
        assert_eq!(store.unseen(&id), None);
    }
    let gone = SessionId::from("../else".to_owned());
    assert!(store.mark_seen(&gone).is_err());
    assert!(!store.is_unseen(&gone, &at));
}
