use super::super::tests::meta;
use super::*;

/// A home with a session and an agent of it.
fn home() -> (tempfile::TempDir, SessionStore) {
    let home = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(home.path());
    for (id, parent) in [("01A", None), ("01B", Some("01A"))] {
        let dir = home.path().join("sessions").join(id);
        std::fs::create_dir_all(&dir).expect("a session");
        let mut meta = meta(id, Some("A title"), "2026-12-19T10:33:00.000Z");
        meta.parent_id = parent.map(servo_agent_plugin_sdk::SessionId::new);
        let meta = serde_json::to_vec(&meta).expect("it serializes");
        std::fs::write(dir.join("meta.json"), meta).expect("its summary");
        let event = r#"{"schema_version":1,"seq":1,"ts":"2026-12-19T10:33:00.000Z","type":"user.message","msg_id":"m1","content":[{"type":"text","text":"Fix it"}]}"#;
        std::fs::write(dir.join("events.jsonl"), format!("{event}\n")).expect("its log");
    }
    (home, store)
}

#[test]
fn what_became_of_each_session_is_said() {
    let (_home, store) = home();
    let said = |archived| match one(&store, "01a", archived) {
        Ok(said) => said,
        Err((why, code)) => format!("{code}: {why}"),
    };
    assert_eq!(said(false), "01A was not archived.");
    assert_eq!(said(true), "Archived 01A. Going on in it brings it back.");
    assert_eq!(said(true), "01A is archived already.");
    assert_eq!(said(false), "01A is not archived any more.");
}

#[test]
fn what_is_refused_says_what_to_do() {
    let (_home, store) = home();
    let (why, code) = one(&store, "01B", true).expect_err("an agent");
    assert_eq!(code, 1);
    assert!(why.to_string().contains("agent of session 01A"), "{why}");
    assert!(why.hint().contains("name 01A"), "{}", why.hint());

    let open = store
        .lock_only(&servo_agent_plugin_sdk::SessionId::new("01B"))
        .expect("open");
    let (why, code) = one(&store, "01A", true).expect_err("its agent is open");
    assert_eq!(code, 1);
    assert!(
        why.hint().contains("servo session stop 01A"),
        "{}",
        why.hint()
    );
    drop(open);

    let (_, code) = one(&store, "02", true).expect_err("there is none");
    assert_eq!(code, 2);
}
