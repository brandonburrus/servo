use super::super::tests::meta;
use super::*;

/// A home with one session, whose log is `broken` or whole.
fn home(broken: bool) -> (tempfile::TempDir, SessionStore, SessionId) {
    let home = tempfile::tempdir().expect("temp dir");
    let dir = home.path().join("sessions/01A");
    fs::create_dir_all(&dir).expect("a session");
    let meta = meta(
        "01A",
        Some("Fix: the *parser*!"),
        "2026-12-19T10:33:00.000Z",
    );
    let meta = serde_json::to_vec(&meta).expect("it serializes");
    fs::write(dir.join("meta.json"), meta).expect("its summary");
    let mut log = r#"{"schema_version":1,"seq":1,"ts":"2026-12-19T10:33:00.000Z","type":"user.message","msg_id":"m1","content":[{"type":"text","text":"Fix it"}]}"#.to_owned();
    log.push('\n');
    if broken {
        log.push_str("not an event\n");
        log.push_str(&log.clone());
    }
    fs::write(dir.join("events.jsonl"), log).expect("its log");
    let store = SessionStore::new(home.path());
    (home, store, SessionId::new("01A"))
}

fn export_to(
    home: &tempfile::TempDir,
    store: &SessionStore,
    request: &ExportRequest,
) -> Result<PathBuf, String> {
    let done = to_home(home.path(), store, &SessionId::new("01A"), request);
    done.map_err(|why| why.to_string())
}

#[test]
fn a_file_is_named_after_the_title_and_never_written_over() {
    let (home, store, _) = home(false);
    let exports = home.path().join("exports");
    let request = ExportRequest::new();
    let first = export_to(&home, &store, &request).expect("written");
    assert_eq!(first, exports.join("fix-the-parser.md"));
    let text = fs::read_to_string(&first).expect("it is there");
    assert!(text.contains("## You\n\nFix it\n"), "{text}");
    let second = export_to(&home, &store, &request).expect("written");
    assert_eq!(second, exports.join("fix-the-parser-2.md"));
    let json = request.with_format(ExportFormat::Json);
    let json = export_to(&home, &store, &json).expect("written");
    assert_eq!(json, exports.join("fix-the-parser.jsonl"));

    let named = ExportRequest::new().with_file(Some("notes.md".into()));
    let path = export_to(&home, &store, &named).expect("written");
    assert_eq!(path, exports.join("notes.md"));
    fs::write(&path, "mine").expect("changed");
    let refused = export_to(&home, &store, &named).expect_err("it exists");
    assert!(refused.contains("notes.md exists already"), "{refused}");
    assert_eq!(fs::read_to_string(&path).expect("it is there"), "mine");

    let elsewhere = home.path().join("other.md");
    let absolute = ExportRequest::new().with_file(Some(elsewhere.clone()));
    assert_eq!(export_to(&home, &store, &absolute), Ok(elsewhere));
    let nowhere = ExportRequest::new().with_file(Some("no/such/folder.md".into()));
    let refused = export_to(&home, &store, &nowhere).expect_err("there is no folder");
    assert!(refused.contains("does not exist"), "{refused}");
}

#[cfg(unix)]
#[test]
fn only_the_owner_can_read_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let (home, store, _) = home(false);
    let path = export_to(&home, &store, &ExportRequest::new()).expect("written");
    let mode = |path: &Path| fs::metadata(path).expect("there").permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().expect("a folder")), 0o700);
}

#[test]
fn nothing_is_left_of_what_could_not_be_written() {
    let (home, store, _) = home(true);
    export_to(&home, &store, &ExportRequest::new()).expect_err("the log is broken");
    let exports = fs::read_dir(home.path().join("exports")).expect("the folder");
    assert_eq!(exports.count(), 0);
    let missing = to_home(
        home.path(),
        &store,
        &SessionId::new("02"),
        &ExportRequest::new(),
    );
    missing.expect_err("there is none");
}
