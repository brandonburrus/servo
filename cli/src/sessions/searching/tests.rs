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
    let shown = text(&found(), &Running::default(), true);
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
    // One that follows another is set apart from it.
    assert!(text(&found(), &Running::default(), false).starts_with("\nFix"));
}

#[test]
fn a_session_without_a_name_still_has_a_heading() {
    let found = Found {
        meta: meta("01A", None, "2026-12-19T10:33:00.000Z"),
        lines: vec![line("01A", Kind::Reply, "a\u{1b}b")],
        more: 0,
    };
    let text = text(&found, &Running::default(), true);
    assert!(text.starts_with("Untitled session  "), "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");
}

#[test]
fn json_has_one_object_for_each_line() {
    let written = written(|out| {
        objects(&found(), &Running::default(), out).expect("written");
    });
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(
        lines,
        [
            r#"{"session_id":"01A","title":"Fix the limiter","cwd":"/work","state":"saved","kind":"title","at":"2026-12-19T10:33:00.000Z","line":"Fix the limiter"}"#,
            r#"{"session_id":"01A","title":"Fix the limiter","cwd":"/work","state":"saved","kind":"prompt","seq":7,"at":"2026-12-19T10:33:00.000Z","line":"Is the limiter fair?"}"#,
            r#"{"session_id":"01A","agent_id":"01B","title":"Fix the limiter","cwd":"/work","state":"saved","kind":"command","seq":7,"at":"2026-12-19T10:33:00.000Z","line":"rg limiter"}"#,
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
