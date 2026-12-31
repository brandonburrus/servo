use std::fs;

use jiff::Timestamp;

use super::{By, KEPT, Line, Outcome};
use crate::state::Store;

fn line(second: i64) -> Line {
    let at = Timestamp::from_second(second).expect("a time");
    Line::skipped(at, By::Time, Outcome::Skipped, "why")
}

#[test]
fn a_log_keeps_its_last_lines() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path());
    assert!(store.read_log("news").expect("no log").is_empty());

    let full = KEPT + KEPT / 10;
    let text: String = (0..full)
        .map(|at| serde_json::to_string(&line(at as i64)).expect("JSON") + "\n")
        .collect();
    fs::create_dir_all(store.dir().join("log")).expect("a folder");
    fs::write(store.log_file("news"), text).expect("written");
    store.add_line("news", &line(-1)).expect("logged");
    let kept = store.read_log("news").expect("a log");
    assert_eq!(kept.len(), KEPT);
    assert_eq!(kept.last(), Some(&line(-1)));
    assert_eq!(kept.first(), Some(&line(full as i64 - KEPT as i64 + 1)));

    store.add_line("news", &line(-2)).expect("logged");
    assert_eq!(store.read_log("news").expect("a log").len(), KEPT + 1);
}

#[test]
fn a_line_that_was_cut_off_is_passed_over() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path());
    store.add_line("news", &line(1)).expect("logged");
    let cut = fs::read_to_string(store.log_file("news")).expect("a log") + "{\"at\":";
    fs::write(store.log_file("news"), cut).expect("written");
    assert_eq!(store.read_log("news").expect("a log"), [line(1)]);
    assert_eq!(Outcome::Completed.as_str(), "completed");
}
