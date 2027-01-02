use std::os::unix::fs::PermissionsExt as _;

use super::*;

fn text() -> OwnText {
    OwnText {
        instructions: Some("Be short.".to_owned()),
        input: "a question".to_owned(),
        answer: None,
    }
}

/// It is for the owner's eyes only, and reads back as it was.
#[test]
fn what_was_said_is_kept_and_read_back() {
    let session = tempfile::tempdir().expect("a folder");
    let id = ReqId::from("side_1");
    text()
        .answered("an answer")
        .keep(session.path(), &id)
        .expect("it is kept");
    text()
        .keep(session.path(), &ReqId::from("side_2"))
        .expect("the folder is there already");

    let mode = |path: PathBuf| {
        let found = std::fs::metadata(path).expect("it is there");
        found.permissions().mode() & 0o777
    };
    let file = session.path().join(file_of(&id).expect("a name"));
    assert_eq!(
        (mode(session.path().join(ASIDES_DIR)), mode(file)),
        (0o700, 0o600)
    );
    let sent = read(session.path(), &id).expect("it reads");
    let whole = SentAside::new(
        Some("Be short.".to_owned()),
        "a question",
        Some("an answer".to_owned()),
    );
    assert_eq!(sent, Some(whole));
}

/// One that was never kept is not one that can't be read.
#[test]
fn what_is_not_there_is_told_from_what_cannot_be_read() {
    let session = tempfile::tempdir().expect("a folder");
    for gone in ["side_1", "../events", ""] {
        let found = read(session.path(), &ReqId::from(gone));
        assert_eq!(found.expect("nothing is wrong"), None, "{gone}");
    }
    let id = ReqId::from("side_1");
    text().keep(session.path(), &id).expect("it is kept");
    let file = session.path().join(file_of(&id).expect("a name"));
    std::fs::write(&file, "{").expect("written");
    assert!(read(session.path(), &id).is_err());
    std::fs::remove_file(&file).expect("removed");
    std::fs::create_dir(&file).expect("a folder in its place");
    assert!(read(session.path(), &id).is_err());
}

/// A request can end after its session was deleted, which stays deleted.
#[test]
fn a_session_that_is_gone_is_not_made_again() {
    let home = tempfile::tempdir().expect("a folder");
    let session = home.path().join("sess_1");
    assert!(text().keep(&session, &ReqId::from("side_1")).is_err());
    assert!(!session.exists());
    assert!(text().keep(home.path(), &ReqId::from("a/b")).is_err());
}
