use std::os::unix::fs::{PermissionsExt as _, symlink};

use super::*;

/// A started session with something in each place a session keeps files.
fn full_session(store: &SessionStore) -> (SessionId, PathBuf) {
    let open = store.create(new_session("/work")).expect("a session");
    let (id, dir) = (open.meta().id, open.dir().to_path_buf());
    append(&dir, &jsonl(&[created(&id, "/work")]));
    fs::write(dir.join(OUTPUTS_DIR).join("bash-1.txt"), "output").expect("an output");
    fs::write(dir.join(SESSION_TMP_DIR).join("scratch"), "scratch").expect("a file");
    (id, dir)
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("a mode");
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path)
        .expect("it exists")
        .permissions()
        .mode()
        & 0o777
}

/// What is left in the directory deleted sessions pass through.
fn left_in_deleted(home: &tempfile::TempDir) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(home.path().join(DELETED_DIR))
        .map(|entries| {
            entries
                .map(|entry| {
                    let name = entry.expect("an entry").file_name();
                    name.to_string_lossy().into_owned()
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// The lock file opened the way [`SessionStore::lock`] opens it, by a process that
/// has not asked for the lock yet.
fn opened_lock(dir: &Path) -> File {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    open_private(&dir.join(LOCK_FILE), &mut options).expect("the lock file")
}

#[test]
fn a_removed_session_is_gone_and_leaves_the_others() {
    let (home, store) = store();
    let (gone, dir) = full_session(&store);
    let (kept, _) = full_session(&store);

    store
        .remove(store.lock_only(&gone).expect("the lock"))
        .expect("removed");

    assert!(!dir.exists());
    assert_eq!(left_in_deleted(&home), Vec::<String>::new());
    assert_eq!(mode(&home.path().join(DELETED_DIR)), 0o700);
    let listed = store.list(None).expect("a listing");
    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.entries[0].id, kept);
    assert!(matches!(
        store.lock_only(&gone),
        Err(StoreError::NotFound(id)) if id == gone
    ));
    assert!(!dir.exists(), "asking for the lock made nothing");
}

/// The Go module cache is written read-only, and a command can take away every
/// permission it likes.
#[test]
fn a_session_holding_directories_nobody_may_write_or_read_is_removed() {
    let (home, store) = store();
    let (id, dir) = full_session(&store);
    let cache = dir.join(SESSION_TMP_DIR).join("go/pkg/mod@v1");
    fs::create_dir_all(cache.join("sub")).expect("directories");
    fs::write(cache.join("sub/file.go"), "package sub").expect("a file");
    fs::write(cache.join("go.mod"), "module").expect("a file");
    set_mode(&cache.join("sub/file.go"), 0o444);
    set_mode(&cache.join("sub"), 0o555);
    set_mode(&cache, 0o555);
    let sealed = dir.join(SESSION_TMP_DIR).join("sealed");
    fs::create_dir_all(sealed.join("inner")).expect("directories");
    fs::write(sealed.join("inner/file"), "x").expect("a file");
    set_mode(&sealed.join("inner"), 0o000);
    set_mode(&sealed, 0o000);
    set_mode(&dir, 0o500);

    store
        .remove(store.lock_only(&id).expect("the lock"))
        .expect("removed");

    assert!(!dir.exists());
    assert_eq!(left_in_deleted(&home), Vec::<String>::new());
}

/// Making a directory writable to remove it must not reach through a link: what
/// the link names is a person's.
#[test]
fn a_link_out_of_the_session_is_removed_and_not_followed() {
    let (home, store) = store();
    let (id, dir) = full_session(&store);
    let outside = home.path().join("outside");
    fs::create_dir(&outside).expect("a directory");
    fs::write(outside.join("keep"), "kept").expect("a file");
    set_mode(&outside, 0o555);
    let sealed = dir.join(SESSION_TMP_DIR).join("sealed");
    fs::create_dir(&sealed).expect("a directory");
    symlink(&outside, sealed.join("link")).expect("a link");
    symlink(outside.join("keep"), sealed.join("file")).expect("a link");
    set_mode(&sealed, 0o500);

    store
        .remove(store.lock_only(&id).expect("the lock"))
        .expect("removed");

    assert!(!dir.exists());
    assert_eq!(mode(&outside), 0o555, "the target keeps its mode");
    assert_eq!(
        fs::read_to_string(outside.join("keep")).expect("the target"),
        "kept"
    );
    set_mode(&outside, 0o755);
}

/// A process that opened the lock file before the session went, and asks for the
/// lock after, gets the lock of a file that is no longer the session's.
#[test]
fn a_lock_file_opened_before_the_session_went_gives_no_lock() {
    let (_home, store) = store();
    let (id, dir) = full_session(&store);
    let early = opened_lock(&dir);
    let probe = opened_lock(&dir);

    store
        .remove(store.lock_only(&id).expect("the lock"))
        .expect("removed");

    assert!(matches!(
        claim(&id, &dir.join(LOCK_FILE), early),
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        held_by(&id, &dir.join(LOCK_FILE), probe),
        Err(StoreError::NotFound(_))
    ));
    assert!(!dir.exists());
}

/// A holder that is removing the session holds nothing a person could wait for.
#[test]
fn a_session_being_removed_has_no_holder_to_name() {
    let (home, store) = store();
    let (id, dir) = full_session(&store);
    let probe = opened_lock(&dir);
    let held = store.lock_only(&id).expect("the lock");
    fs::rename(&dir, home.path().join("aside")).expect("moved away");

    assert!(matches!(
        held_by(&id, &dir.join(LOCK_FILE), probe),
        Err(StoreError::NotFound(_))
    ));
    drop(held);
}

/// Another file under the lock's name is one another process made to lock: two
/// processes would otherwise each hold a lock on the same session.
#[test]
fn a_lock_file_that_was_replaced_gives_no_lock() {
    let (_home, store) = store();
    let (id, dir) = full_session(&store);
    let early = opened_lock(&dir);
    fs::remove_file(dir.join(LOCK_FILE)).expect("the lock file goes");
    let held = store.lock_only(&id).expect("the lock on a new file");

    assert!(matches!(
        claim(&id, &dir.join(LOCK_FILE), early),
        Err(StoreError::SessionLocked { pid: Some(pid), .. }) if pid == std::process::id()
    ));
    drop(held);
}

/// The lock on a directory that went between the look and the open is refused, and
/// neither the directory nor a lock file is made for it.
#[test]
fn locking_a_directory_that_is_gone_makes_nothing() {
    let (_home, store) = store();
    let id = crate::id::new_session_id();
    let dir = store.dir(&id).expect("a path");
    fs::create_dir_all(store.root()).expect("the store");

    assert!(matches!(
        store.lock(&id, &dir),
        Err(StoreError::NotFound(_))
    ));
    assert!(!dir.exists());
}

/// Whoever wins the lock, nobody owns a session once it is gone, and one of the
/// contenders is always the one that removed it.
#[test]
fn a_session_removed_under_contention_is_owned_by_nobody_afterwards() {
    for _ in 0..40 {
        let (home, store) = store();
        let (id, dir) = full_session(&store);
        let start = std::sync::Barrier::new(8);
        let removed: usize = thread::scope(|scope| {
            let contenders: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        loop {
                            match store.lock_only(&id) {
                                Ok(locked) => {
                                    assert!(
                                        locked.dir().join(EVENTS_FILE).is_file(),
                                        "a lock is only given on a whole session"
                                    );
                                    store.remove(locked).expect("removed");
                                    return 1;
                                }
                                Err(StoreError::SessionLocked { .. }) => thread::yield_now(),
                                Err(StoreError::NotFound(_)) => return 0,
                                Err(error) => panic!("{error}"),
                            }
                        }
                    })
                })
                .collect();
            contenders
                .into_iter()
                .map(|contender| contender.join().expect("no panic"))
                .sum()
        });

        assert_eq!(removed, 1, "one lock was given, and it removed the session");
        assert!(!dir.exists());
        assert_eq!(left_in_deleted(&home), Vec::<String>::new());
    }
}

#[test]
fn a_leftover_under_the_same_name_does_not_stop_a_removal() {
    let (home, store) = store();
    let (id, dir) = full_session(&store);
    let leftover = home.path().join(DELETED_DIR).join(id.as_str());
    fs::create_dir_all(leftover.join("sealed/inner")).expect("a leftover");
    set_mode(&leftover.join("sealed"), 0o000);

    store
        .remove(store.lock_only(&id).expect("the lock"))
        .expect("removed");

    assert!(!dir.exists());
    assert_eq!(left_in_deleted(&home), Vec::<String>::new());
}

/// Nothing is removed where the session is: a session that cannot be moved aside
/// whole stays whole, and its lock is free for the next attempt.
#[test]
fn a_session_that_cannot_be_moved_aside_is_left_whole() {
    let (home, store) = store();
    let (id, dir) = full_session(&store);
    let elsewhere = home.path().join("elsewhere");
    fs::create_dir(&elsewhere).expect("a directory");
    symlink(&elsewhere, home.path().join(DELETED_DIR)).expect("a link");

    assert!(matches!(
        store.remove(store.lock_only(&id).expect("the lock")),
        Err(StoreError::Io { .. })
    ));

    assert_eq!(store.open(&id).expect("still whole").events().len(), 1);
    assert!(dir.join(OUTPUTS_DIR).join("bash-1.txt").is_file());
    assert_eq!(fs::read_dir(&elsewhere).expect("the target").count(), 0);
}

#[test]
fn what_a_crash_left_in_deleted_is_emptied() {
    let (home, store) = store();
    let (_, kept) = full_session(&store);
    let deleted = home.path().join(DELETED_DIR);
    fs::create_dir_all(deleted.join("01HALF/tmp/sealed/inner")).expect("a leftover");
    set_mode(&deleted.join("01HALF/tmp/sealed"), 0o000);
    fs::write(deleted.join("stray"), "").expect("a file");
    let outside = home.path().join("outside");
    fs::create_dir(&outside).expect("a directory");
    fs::write(outside.join("keep"), "kept").expect("a file");
    symlink(&outside, deleted.join("01LINK")).expect("a link");

    store.empty_deleted().expect("emptied");

    assert_eq!(left_in_deleted(&home), Vec::<String>::new());
    assert!(outside.join("keep").is_file());
    assert!(kept.is_dir());
}

#[test]
fn emptying_when_nothing_was_ever_deleted_makes_nothing() {
    let (home, store) = store();

    store.empty_deleted().expect("nothing to do");

    assert!(!home.path().join(DELETED_DIR).exists());
}

#[test]
fn emptying_refuses_a_link_in_place_of_the_directory() {
    let (home, store) = store();
    let outside = home.path().join("outside");
    fs::create_dir(&outside).expect("a directory");
    fs::write(outside.join("keep"), "kept").expect("a file");
    symlink(&outside, home.path().join(DELETED_DIR)).expect("a link");

    assert!(matches!(store.empty_deleted(), Err(StoreError::Io { .. })));
    assert!(outside.join("keep").is_file());
}

/// Two processes that start at once both empty the directory, over the same files.
#[test]
fn processes_emptying_at_once_all_succeed() {
    for _ in 0..3 {
        let (home, store) = store();
        let deleted = home.path().join(DELETED_DIR);
        for session in 0..4 {
            let sealed = deleted.join(format!("01S{session}/tmp/sealed"));
            fs::create_dir_all(&sealed).expect("a leftover");
            for file in 0..60 {
                fs::write(sealed.join(format!("{file}")), "").expect("a file");
                fs::create_dir(sealed.join(format!("d{file}"))).expect("a directory");
            }
            set_mode(&sealed, 0o500);
        }
        let start = std::sync::Barrier::new(4);
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    start.wait();
                    store.empty_deleted().expect("emptied");
                });
            }
        });
        assert_eq!(left_in_deleted(&home), Vec::<String>::new());
    }
}

/// A process that starts while another is removing a session empties the directory
/// the session is passing through, and neither fails for it.
#[test]
fn a_removal_and_an_emptying_of_the_same_session_both_succeed() {
    for _ in 0..20 {
        let (home, store) = store();
        let (id, dir) = full_session(&store);
        for file in 0..100 {
            fs::create_dir(dir.join(SESSION_TMP_DIR).join(format!("{file}"))).expect("a directory");
        }
        let locked = store.lock_only(&id).expect("the lock");
        thread::scope(|scope| {
            let removal = scope.spawn(|| store.remove(locked));
            while !removal.is_finished() {
                store.empty_deleted().expect("emptied");
            }
            removal.join().expect("no panic").expect("removed");
        });
        assert!(!dir.exists());
        assert_eq!(left_in_deleted(&home), Vec::<String>::new());
    }
}

/// Even the owner cannot remove a locked file, and a command may lock one.
#[cfg(target_os = "macos")]
#[test]
fn a_scratch_file_that_does_not_go_keeps_nothing_else() {
    let (home, store) = store();
    let (id, dir) = full_session(&store);
    let flag = |flag: &str, path: &Path| {
        let ran = std::process::Command::new("chflags")
            .arg(flag)
            .arg(path)
            .status();
        assert!(ran.expect("chflags runs").success());
    };
    flag("uchg", &dir.join(SESSION_TMP_DIR).join("scratch"));

    assert!(
        store
            .remove(store.lock_only(&id).expect("the lock"))
            .is_err()
    );
    let left = home.path().join(DELETED_DIR).join(id.as_str());
    let names: Vec<_> = fs::read_dir(&left)
        .expect("what is left")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(names, [SESSION_TMP_DIR]);

    flag("nouchg", &left.join(SESSION_TMP_DIR).join("scratch"));
    store.empty_deleted().expect("removed");
    assert_eq!(left_in_deleted(&home), Vec::<String>::new());
}
