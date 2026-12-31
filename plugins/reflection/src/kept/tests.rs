use std::os::unix::fs::PermissionsExt as _;

use super::*;

fn pass(at: i64) -> Pass {
    Pass {
        marked: None,
        at,
        model: "mine/small".to_owned(),
        cost_micros: None,
        outcomes: Vec::new(),
        offered: Vec::new(),
        dropped: Vec::new(),
    }
}

#[test]
fn what_is_spent_counts_for_one_day() {
    let home = tempfile::tempdir().unwrap();
    let kept = Kept::new(home.path());
    assert_eq!(kept.spent().unwrap(), 0);
    kept.spend(500, 0).unwrap();
    kept.spend(120, 500).unwrap();
    assert_eq!(kept.spent().unwrap(), 120);
    let file = kept.folder().join(STATE_FILE);
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    let mut state = kept.state().unwrap();
    state.day = "2026-01-01".to_owned();
    files::write(&file, &state).unwrap();
    assert_eq!(kept.spent().unwrap(), 0);
}

#[test]
fn a_project_that_was_looked_at_is_known_until_that_says_nothing_any_more() {
    let home = tempfile::tempdir().unwrap();
    let kept = Kept::new(home.path());
    assert_eq!(kept.looked("/work/shop"), 0);
    kept.look("/work/shop").unwrap();
    assert!(now() - kept.looked("/work/shop") < 60);

    let mut state = kept.state().unwrap();
    state.looked.insert("/work/shop".to_owned(), 5);
    files::write(&kept.folder().join(STATE_FILE), &state).unwrap();
    kept.look("/work/other").unwrap();
    assert_eq!(kept.looked("/work/shop"), 0);
}

#[test]
fn a_session_keeps_the_last_passes_and_a_deleted_one_none() {
    let home = tempfile::tempdir().unwrap();
    let kept = Kept::new(home.path());
    let id = SessionId::from("ses_1");
    let mut about = About {
        passes: (0..12).map(pass).collect(),
        ..About::default()
    };
    kept.keep(&id, &mut about).unwrap();
    assert!(!home.path().join(SESSIONS_DIR).exists());

    std::fs::create_dir_all(home.path().join(SESSIONS_DIR).join("ses_1")).unwrap();
    kept.keep(&id, &mut about).unwrap();
    let read = kept.about(&id).unwrap();
    assert_eq!(read, about);
    assert_eq!(read.passes.first().map(|pass| pass.at), Some(2));
    assert_eq!(read.passes.len(), PASSES);
}

#[test]
fn one_pass_runs_at_a_time() {
    let home = tempfile::tempdir().unwrap();
    let kept = Kept::new(home.path());
    let held = kept.lock().unwrap();
    assert!(held.is_some());
    assert!(kept.lock().unwrap().is_none());
    drop(held);
    assert!(kept.lock().unwrap().is_some());
}

#[test]
fn a_link_in_place_of_a_file_is_not_followed() {
    let home = tempfile::tempdir().unwrap();
    let kept = Kept::new(home.path());
    kept.spend(5, 0).unwrap();
    let file = kept.folder().join(STATE_FILE);
    let other = home.path().join("other.json");
    std::fs::rename(&file, &other).unwrap();
    std::os::unix::fs::symlink(&other, &file).unwrap();
    assert!(kept.spent().is_err());
}

/// What was spent is not forgotten because a file is damaged, and the file stays for whoever
/// repairs it.
#[test]
fn a_file_that_cannot_be_read_is_neither_empty_nor_written_over() {
    let home = tempfile::tempdir().unwrap();
    let kept = Kept::new(home.path());
    kept.spend(5, 0).unwrap();
    let file = kept.folder().join(STATE_FILE);
    std::fs::write(&file, "{ \"day\": 3").unwrap();
    let why = kept.spent().unwrap_err().to_string();
    assert!(why.contains(STATE_FILE), "{why}");
    assert!(kept.spend(5, 0).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ \"day\": 3");
}
