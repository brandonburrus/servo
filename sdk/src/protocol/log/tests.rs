use std::io::Write as _;

use tempfile::NamedTempFile;

use super::{LogReadError, visit_committed};

fn created(version: u32) -> Vec<u8> {
    format!(
        "{{\"type\":\"session.created\",\"schema_version\":{version},\"servo_version\":\"0.9.0\"}}\n"
    )
    .into_bytes()
}

fn collect(path: &std::path::Path) -> Result<Vec<Vec<u8>>, LogReadError<std::convert::Infallible>> {
    let mut lines = Vec::new();
    visit_committed(path, |_, line| {
        lines.push(line.to_vec());
        Ok::<(), std::convert::Infallible>(())
    })?;
    Ok(lines)
}

#[test]
fn complete_lines_are_visited_and_a_torn_tail_is_ignored() {
    let mut file = NamedTempFile::new().expect("temp file");
    file.write_all(&created(4)).expect("write");
    file.write_all(b"{\"type\":\"turn.started\",\"seq\":2}\n{\"type\":\"torn")
        .expect("write");
    let lines = collect(file.path()).expect("read");
    assert_eq!(lines.len(), 2);
    assert!(lines[1].starts_with(b"{\"type\":\"turn.started\""));
}

#[test]
fn a_newer_schema_is_named_before_any_line_is_visited() {
    let mut file = NamedTempFile::new().expect("temp file");
    file.write_all(&created(99)).expect("write");
    let error = collect(file.path()).expect_err("newer schema refused");
    assert!(matches!(
        error,
        LogReadError::NewerLog {
            schema_version: 99,
            ..
        }
    ));
}

#[test]
fn an_old_unsupported_schema_is_refused() {
    let mut file = NamedTempFile::new().expect("temp file");
    file.write_all(&created(0)).expect("write");
    let error = collect(file.path()).expect_err("old schema refused");
    assert!(matches!(
        error,
        LogReadError::UnsupportedSchema { schema_version: 0 }
    ));
}

#[cfg(unix)]
#[test]
fn a_symlink_is_refused() {
    let target = NamedTempFile::new().expect("temp file");
    let dir = tempfile::tempdir().expect("temp dir");
    let link = dir.path().join("events.jsonl");
    std::os::unix::fs::symlink(target.path(), &link).expect("symlink");
    let error = collect(&link).expect_err("link refused");
    assert!(matches!(error, LogReadError::Link(_)));
}

#[cfg(unix)]
#[test]
fn a_dangling_symlink_is_refused_as_a_link() {
    let dir = tempfile::tempdir().expect("temp dir");
    let link = dir.path().join("events.jsonl");
    std::os::unix::fs::symlink(dir.path().join("absent"), &link).expect("symlink");
    let error = collect(&link).expect_err("link refused");
    assert!(matches!(error, LogReadError::Link(_)));
}

#[test]
fn a_missing_log_is_an_io_not_found_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let error = collect(&dir.path().join("events.jsonl")).expect_err("nothing to read");
    assert!(matches!(
        error,
        LogReadError::Io(ref cause) if cause.kind() == std::io::ErrorKind::NotFound
    ));
}

#[cfg(unix)]
#[test]
fn a_link_swapped_in_after_the_name_was_inspected_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let log = dir.path().join("events.jsonl");
    std::fs::write(&log, created(4)).expect("write");
    let inspected = std::fs::symlink_metadata(&log).expect("metadata");

    let target = NamedTempFile::new().expect("temp file");
    std::fs::remove_file(&log).expect("remove");
    std::os::unix::fs::symlink(target.path(), &log).expect("symlink");

    let error = super::open_inspected::<std::convert::Infallible>(&log, &inspected)
        .expect_err("swapped link refused");
    assert!(matches!(error, LogReadError::Link(_)));
}
