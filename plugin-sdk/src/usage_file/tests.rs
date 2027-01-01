use std::fs;
use std::time::UNIX_EPOCH;

use super::*;
use crate::EVENTS_FILE;

fn saved(dir: &Path, requests: Vec<KeptRequest>) -> SessionUsage {
    let log = dir.join(EVENTS_FILE);
    let meta = fs::metadata(&log).expect("a log");
    SessionUsage::new(meta.len(), modified_ns(&meta), requests)
}

fn request(model: &str) -> KeptRequest {
    KeptRequest::new("2026-12-18", "mock", model)
}

#[test]
fn a_saved_summary_reads_back_while_its_log_is_unchanged() {
    let dir = tempfile::tempdir().expect("a dir");
    let log = dir.path().join(EVENTS_FILE);
    fs::write(&log, "{\"seq\":1}\n").expect("a log");
    let summary = saved(dir.path(), vec![request("scenario")]);
    let bytes = serde_json::to_vec(&summary).expect("json");
    fs::write(path(dir.path()), &bytes).expect("written");

    assert_eq!(read_for(dir.path(), &log), Some(summary));
}

#[test]
fn a_log_that_changed_or_is_a_link_is_not_described() {
    let dir = tempfile::tempdir().expect("a dir");
    let log = dir.path().join(EVENTS_FILE);
    fs::write(&log, "{\"seq\":1}\n").expect("a log");
    let summary = saved(dir.path(), vec![request("scenario")]);
    assert!(summary.describes(&log));

    fs::write(&log, "{\"seq\":1}\n{\"seq\":2}\n").expect("a longer log");
    assert!(!summary.describes(&log));

    // Same length, changed time.
    let meta = fs::metadata(&log).expect("meta");
    let later = meta
        .modified()
        .expect("a time")
        .duration_since(UNIX_EPOCH)
        .expect("after the epoch")
        + std::time::Duration::from_secs(2);
    let later = UNIX_EPOCH + later;
    let file = fs::File::options().write(true).open(&log).expect("open");
    file.set_modified(later).expect("a time");
    assert!(!summary.describes(&log));

    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&log, &link).expect("a link");
    assert!(!summary.describes(&link));
}

#[test]
fn anything_but_this_version_is_not_read() {
    let dir = tempfile::tempdir().expect("a dir");
    let log = dir.path().join(EVENTS_FILE);
    fs::write(&log, "{\"seq\":1}\n").expect("a log");
    let mut summary = saved(dir.path(), vec![request("scenario")]);
    summary.v = USAGE_FILE_VERSION + 1;
    fs::write(path(dir.path()), serde_json::to_vec(&summary).unwrap()).expect("written");
    assert_eq!(read(dir.path()), None);

    fs::write(path(dir.path()), b"not json").expect("written");
    assert_eq!(read(dir.path()), None);
}

#[test]
fn there_is_no_saved_summary_without_a_file() {
    let dir = tempfile::tempdir().expect("a dir");
    assert_eq!(read(dir.path()), None);
}
