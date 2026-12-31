use std::os::unix::fs::symlink;

use super::*;

fn mode(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

#[test]
fn a_file_is_replaced_whole_and_private_and_a_link_is_not_followed() {
    let temp = tempfile::tempdir().expect("temp");
    let (file, other) = (temp.path().join("file"), temp.path().join("other"));
    fs::write(&other, "kept").expect("file");
    symlink(&other, &file).expect("link");
    for sync in [Sync::Full, Sync::BeforeLog, Sync::Not] {
        Replace::new(&file)
            .synced(sync)
            .write(b"new")
            .expect("written");
        assert_eq!(fs::read(&file).expect("read"), b"new");
    }
    assert!(!fs::symlink_metadata(&file).expect("metadata").is_symlink());
    assert_eq!(fs::read(&other).expect("read"), b"kept");
    assert_eq!(mode(&file), 0o600);
    assert_eq!(fs::read_dir(temp.path()).expect("folder").count(), 2);
}

#[test]
fn the_mode_of_the_owners_file_stays_when_asked() {
    let temp = tempfile::tempdir().expect("temp");
    let file = temp.path().join("file");
    Replace::new(&file).keeping_mode().write(b"a").expect("new");
    fs::set_permissions(&file, Permissions::from_mode(0o751)).expect("mode");
    Replace::new(&file).keeping_mode().write(b"b").expect("old");
    assert_eq!(mode(&file), 0o751);
}

#[test]
fn a_write_that_fails_leaves_nothing_behind() {
    let temp = tempfile::tempdir().expect("temp");
    let folder = temp.path().join("folder");
    fs::create_dir(&folder).expect("folder");
    replace(&folder, b"x").expect_err("a folder is in the way");
    replace(&temp.path().join("none/file"), b"x").expect_err("no folder");
    assert_eq!(fs::read_dir(temp.path()).expect("folder").count(), 1);
}

#[test]
fn a_missing_file_is_not_an_unreadable_one() {
    let temp = tempfile::tempdir().expect("temp");
    let file = temp.path().join("file");
    assert_eq!(read(&file, 9).expect("missing"), None);
    assert_eq!(read_json::<u32>(&file, 9).expect("missing"), None);
    fs::write(&file, "17").expect("file");
    assert_eq!(read_json::<u32>(&file, 9).expect("json"), Some(17));
    assert_eq!(read_text(&file, 2).expect("text").as_deref(), Some("17"));
    let long = read(&file, 1).expect_err("too long");
    assert_eq!(long.kind(), ErrorKind::FileTooLarge);
    let broken = read_json::<Vec<u32>>(&file, 9).expect_err("not a list");
    assert_eq!(broken.kind(), ErrorKind::InvalidData);
    symlink(&file, temp.path().join("link")).expect("link");
    read(&temp.path().join("link"), 9).expect_err("a link");
    read(temp.path(), 9).expect_err("a folder");
}

#[test]
fn a_lock_is_waited_for_and_not_for_ever() {
    let temp = tempfile::tempdir().expect("temp");
    let file = temp.path().join("lock");
    let held = lock(&file, Duration::ZERO).expect("free");
    let refused = lock(&file, Duration::from_millis(5)).expect_err("held");
    assert_eq!(refused.kind(), ErrorKind::TimedOut);
    drop(held);
    lock(&file, Duration::ZERO).expect("free again");
}

#[test]
fn a_pinned_walk_shows_every_part_and_takes_no_link() {
    let temp = tempfile::tempdir().expect("temp");
    let base = temp.path().canonicalize().expect("path");
    fs::create_dir_all(base.join("in/a")).expect("folders");
    fs::write(base.join("in/a/file"), "words").expect("file");
    symlink(base.join("in"), base.join("link")).expect("link");
    let mut seen = Vec::new();
    let file = base.join("in/a/file");
    open_pinned(&file, |id| {
        seen.push(id);
        Ok(())
    })
    .expect("opened");
    assert_eq!(seen.len(), file.components().count());
    let id = |path: &Path| FileId::of(&fs::metadata(path).expect("metadata"));
    assert_eq!(seen.last(), Some(&id(&file)));
    open_pinned(&base.join("link/a/file"), |_| Ok(())).expect_err("a link");
    open_pinned(Path::new("in/a"), |_| Ok(())).expect_err("not whole");
    let closed = id(&base.join("in"));
    let refuse = |at| match at == closed {
        true => Err(ErrorKind::PermissionDenied.into()),
        false => Ok(()),
    };
    open_pinned(&file, refuse).expect_err("a closed folder");
    // Whoever may pass through a folder need not be able to list it.
    fs::set_permissions(base.join("in"), Permissions::from_mode(0o311)).expect("mode");
    let opened = open_pinned(&file, |_| Ok(()));
    fs::set_permissions(base.join("in"), Permissions::from_mode(0o755)).expect("mode");
    assert!(opened.is_ok() || cfg!(target_os = "macos"));
}

#[test]
fn a_name_that_somebody_took_is_left_alone() {
    let temp = tempfile::tempdir().expect("temp");
    let serial = SERIAL.load(Ordering::Relaxed);
    let names = (serial..serial + 20).map(|at| format!(".file.{}.{at}.tmp", std::process::id()));
    let taken: Vec<PathBuf> = names.map(|name| temp.path().join(name)).collect();
    for file in &taken {
        fs::write(file, "somebody else's").expect("file");
    }
    replace(&temp.path().join("file"), b"new").expect("written");
    for file in &taken {
        assert_eq!(fs::read(file).expect("read"), b"somebody else's");
    }
}
