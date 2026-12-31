use std::os::unix::fs::PermissionsExt as _;

use super::*;

#[test]
fn a_temporary_home_is_private_and_goes() {
    let home = Home::temporary().expect("a home");
    let path = home.path.clone();
    let mode = std::fs::metadata(&path)
        .expect("it is there")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    std::fs::write(path.join("file"), "text").expect("written");
    drop(home);
    assert!(!path.exists());
}

#[test]
fn a_home_that_is_kept_stays() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("a/b");
    drop(Home::kept(&path).expect("a home"));
    assert!(path.is_dir());
}

#[test]
fn what_a_killed_program_left_is_removed_and_nothing_else() {
    let folder = tempfile::tempdir().expect("a folder");
    let of = |name: &str, lock: bool, is_old: bool| {
        let path = folder.path().join(name);
        std::fs::create_dir(&path).expect("made");
        if lock {
            std::fs::write(path.join(LOCK), "").expect("written");
        }
        if is_old {
            let old = SystemTime::now() - 2 * JUST_MADE;
            let made = File::open(&path).expect("it is there");
            made.set_modified(old).expect("it is mine");
        }
        path
    };
    let left = [
        of("servo-agent-1-0-ab", true, true),
        of("servo-agent-2-0-ab", false, true),
    ];
    // Its number says nothing: the program can be in another container.
    let in_use = of("servo-agent-3-0-ab", true, true);
    let held = File::open(in_use.join(LOCK)).expect("it is there");
    held.lock().expect("nobody has it");
    let others = [
        in_use,
        of("servo-agent-4-0-ab", true, false),
        of("other", true, true),
    ];
    remove_left(folder.path());
    assert!(left.iter().all(|path| !path.exists()));
    assert!(others.iter().all(|path| path.exists()));
}

#[test]
fn a_temporary_home_says_that_it_is_in_use() {
    let home = Home::temporary().expect("a home");
    let lock = File::open(home.path.join(LOCK)).expect("it is there");
    assert!(lock.try_lock().is_err());
}
