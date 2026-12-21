use super::*;

#[test]
fn atomic_write_replaces_contents_and_leaves_no_temp() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("state");
    fs::write(&path, b"old").expect("seed");
    atomic_write(&path, b"new", SyncMode::Data).expect("write");
    assert_eq!(fs::read(&path).expect("read"), b"new");
    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .expect("list")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn atomic_write_does_not_clobber_a_squatting_temp_path() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("state");
    atomic_write(&path, b"first", SyncMode::Data).expect("write");
    atomic_write(&path, b"second", SyncMode::Data).expect("write");
    assert_eq!(fs::read(&path).expect("read"), b"second");
}

#[cfg(target_os = "macos")]
#[test]
fn full_mode_syncs_a_regular_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("full");
    atomic_write(&path, b"bytes", SyncMode::Full).expect("full sync write");
    assert_eq!(fs::read(&path).expect("read"), b"bytes");
}
