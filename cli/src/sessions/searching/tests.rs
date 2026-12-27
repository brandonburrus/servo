use std::path::Path;

use super::super::tests::meta;
use super::*;

fn line(session: &str, kind: Kind, text: &str) -> Line {
    Line {
        session: SessionId::from(session.to_owned()),
        kind,
        seq: (kind != Kind::Title).then_some(7),
        at: "2026-12-19T10:33:00.000Z".to_owned(),
        text: text.to_owned(),
    }
}

fn found() -> Found {
    Found {
        meta: meta("01A", Some("Fix the limiter"), "2026-12-19T10:33:00.000Z"),
        lines: vec![
            line("01A", Kind::Title, "Fix the limiter"),
            line("01A", Kind::Prompt, "Is the limiter fair?"),
            line("01B", Kind::Command, "rg limiter"),
        ],
        more: 4,
    }
}

fn written(write: impl FnOnce(&mut Out<&mut Vec<u8>>)) -> String {
    let mut bytes = Vec::new();
    write(&mut Out::new(&mut bytes));
    String::from_utf8(bytes).expect("text")
}

#[test]
fn a_session_is_shown_with_its_lines() {
    let shown = text(&found(), &Running::default(), false, true);
    let lines: Vec<&str> = shown.lines().collect();
    assert!(
        lines[0].starts_with("Fix the limiter  2026-12-19 10:33  /work"),
        "{shown}"
    );
    assert!(lines[0].ends_with("  01A"), "{shown}");
    assert_eq!(
        lines[1..],
        ["  > Is the limiter fair?", "  $ rg limiter", "  and 4 more"]
    );
    let archived = text(&found(), &Running::default(), true, true);
    assert!(archived.contains("  archived  01A\n"), "{archived}");
    // One that follows another is set apart from it.
    assert!(text(&found(), &Running::default(), false, false).starts_with("\nFix"));
}

#[test]
fn a_session_without_a_name_still_has_a_heading() {
    let found = Found {
        meta: meta("01A", None, "2026-12-19T10:33:00.000Z"),
        lines: vec![line("01A", Kind::Reply, "a\u{1b}b")],
        more: 0,
    };
    let text = text(&found, &Running::default(), false, true);
    assert!(text.starts_with("Untitled session  "), "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");
}

#[test]
fn json_has_one_object_for_each_line() {
    let written = written(|out| {
        objects(&found(), &Running::default(), false, out).expect("written");
    });
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(
        lines,
        [
            r#"{"session_id":"01A","title":"Fix the limiter","cwd":"/work","state":"saved","archived":false,"kind":"title","at":"2026-12-19T10:33:00.000Z","line":"Fix the limiter"}"#,
            r#"{"session_id":"01A","title":"Fix the limiter","cwd":"/work","state":"saved","archived":false,"kind":"prompt","seq":7,"at":"2026-12-19T10:33:00.000Z","line":"Is the limiter fair?"}"#,
            r#"{"session_id":"01A","agent_id":"01B","title":"Fix the limiter","cwd":"/work","state":"saved","archived":false,"kind":"command","seq":7,"at":"2026-12-19T10:33:00.000Z","line":"rg limiter"}"#,
        ]
    );
}

#[test]
fn nothing_found_is_said_to_a_person_and_not_in_json() {
    let home = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(home.path());
    let query = Query::new("needle").expect("a word");
    for (json, said) in [(false, "No session matches.\n"), (true, "")] {
        let args = SearchArgs {
            text: "needle".to_owned(),
            here: false,
            since: None,
            limit: None,
            json,
        };
        let shown = written(|out| {
            let running = Running::default();
            show(&store, &query, &args, Path::new("/"), &running, out).expect("a search");
        });
        assert_eq!(shown, said);
    }
}

/// Each kind of line and where it is go along to a surface.
#[test]
fn a_surface_is_told_of_the_lines() {
    let told = told(found());
    assert_eq!((told.meta.id.as_str(), told.more), ("01A", 4));
    let lines: Vec<_> = told
        .matches
        .iter()
        .map(|line| (line.session.as_str(), line.seq, line.kind))
        .collect();
    assert_eq!(
        lines,
        [
            ("01A", 0, FoundKind::Title),
            ("01A", 7, FoundKind::Prompt),
            ("01B", 7, FoundKind::Command)
        ]
    );
}

/// What a surface gets for `query` in a home with one session that says "needle", of `project`.
fn streams(query: &SessionQuery, project: &Path, stop: bool) -> Vec<SearchItem> {
    let home = tempfile::tempdir().expect("temp dir");
    let dir = home.path().join("sessions").join("01A");
    std::fs::create_dir_all(&dir).expect("a session");
    let mut meta = meta("01A", Some("A needle"), "2026-12-19T10:33:00.000Z");
    meta.cwd = project.display().to_string();
    let meta = serde_json::to_vec(&meta).expect("it serializes");
    std::fs::write(dir.join("meta.json"), meta).expect("its summary");
    let event = r#"{"schema_version":1,"seq":1,"ts":"2026-12-19T10:33:00.000Z","type":"user.message","msg_id":"m1","content":[{"type":"text","text":"Find the needle"}]}"#;
    std::fs::write(dir.join("events.jsonl"), format!("{event}\n")).expect("its log");
    let items = std::cell::RefCell::new(Vec::new());
    let store = SessionStore::new(home.path());
    stream(&store, query, &AtomicBool::new(stop), |item| {
        items.borrow_mut().push(item.expect("it is read"));
        true
    });
    items.into_inner()
}

#[test]
fn a_surface_gets_what_is_found_in_the_project_it_asks_for() {
    let folder = tempfile::tempdir().expect("temp dir");
    let other = tempfile::tempdir().expect("temp dir");
    let query = SessionQuery::new("needle");
    let found = streams(&query, folder.path(), false);
    let [SearchItem::Found(found)] = &found[..] else {
        panic!("one session: {found:?}");
    };
    assert_eq!(found.meta.id.as_str(), "01A");

    let within = |dir: &Path| query.clone().with_project(Some(dir.to_path_buf()));
    assert_eq!(
        streams(&within(folder.path()), folder.path(), false).len(),
        1
    );
    assert!(streams(&within(other.path()), folder.path(), false).is_empty());
    assert!(streams(&SessionQuery::new("  "), folder.path(), false).is_empty());
    assert!(
        streams(&query, folder.path(), true).is_empty(),
        "it was ended"
    );
}
