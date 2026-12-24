use super::*;

/// What the marker in `dir` says, or `None` for a session with no marker.
fn marker(dir: &Path) -> Option<String> {
    fs::read_to_string(dir.join(UNSAVED_FILE)).ok()
}

/// A run that is not saved, started and closed again.
fn unsaved_run(store: &SessionStore, cwd: &str) -> SessionId {
    let open = store.create_unsaved(new_session(cwd)).expect("a session");
    let id = open.meta().id;
    append(open.dir(), &jsonl(&[created(&id, cwd)]));
    id
}

/// A child of `parent`, started and closed again.
fn child_of(store: &SessionStore, parent: &SessionId, depth: u8) -> SessionId {
    let open = store
        .create_child(parent, depth, new_session("/work"))
        .expect("a child");
    let id = open.meta().id;
    append(
        open.dir(),
        &jsonl(&[spawned(&id, "/work", Some(parent), depth)]),
    );
    id
}

/// A stored session under a name of the test's choosing, marked as below `top`
/// when there is one.
fn stored_as(store: &SessionStore, name: &str, top: Option<&str>) -> PathBuf {
    let id = named(name);
    let dir = store.dir(&id).expect("a plain name");
    fs::create_dir_all(&dir).expect("a session directory");
    append(&dir, &jsonl(&[created(&id, "/work")]));
    if let Some(top) = top {
        fs::write(dir.join(UNSAVED_FILE), top).expect("the marker");
    }
    dir
}

/// [`forkable`], marked as an unsaved run of its own: a session whose log cites only
/// what is stored, which is what a fork copies.
fn forkable_unsaved(store: &SessionStore) -> SessionId {
    let (id, dir) = forkable(store);
    fs::write(dir.join(UNSAVED_FILE), id.as_str()).expect("the marker");
    id
}

fn ids(metas: &[SessionMeta]) -> Vec<&str> {
    metas.iter().map(|meta| meta.id.as_str()).collect()
}

/// How many directories the store holds.
fn directories(store: &SessionStore) -> usize {
    fs::read_dir(store.root()).map_or(0, Iterator::count)
}

/// The marker is there before the first event is, so no crash can leave a log that
/// a listing would take for a saved session.
#[test]
fn a_run_that_is_not_saved_is_marked_with_its_own_id_before_its_first_event() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_home, store) = store();
    let open = store
        .create_unsaved(new_session("/work"))
        .expect("a session");

    assert_eq!(
        marker(open.dir()).as_deref().map(str::trim),
        Some(open.meta().id.as_str())
    );
    let meta = fs::symlink_metadata(open.dir().join(UNSAVED_FILE)).expect("the marker");
    assert!(meta.is_file());
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    assert!(!open.dir().join(EVENTS_FILE).exists(), "nothing is logged");
}

#[test]
fn a_saved_session_and_its_children_have_no_marker() {
    let (_home, store) = store();
    let (parent, dir) = golden_session(&store);
    let child = child_of(&store, &parent, 1);

    assert_eq!(marker(&dir), None);
    assert_eq!(marker(&store.dir(&child).expect("a path")), None);
}

#[test]
fn every_session_below_an_unsaved_run_names_the_run_at_the_top() {
    let (_home, store) = store();
    let top = forkable_unsaved(&store);
    let child = child_of(&store, &top, 1);
    let grandchild = child_of(&store, &child, 2);
    let forked = store.fork_below(&top, 1).expect("a forked child").id;
    let below_forked = store.fork_below(&forked, 2).expect("one below it").id;

    let named = [&child, &grandchild, &forked, &below_forked].map(|id| {
        let marker = marker(&store.dir(id).expect("a path")).expect("a marker");
        marker.trim() == top.as_str()
    });
    assert_eq!(named, [true; 4], "child, grandchild, forked, below forked");
}

/// A child made without the marker its parent has would outlive a run that was to
/// leave nothing behind, so a marker that will not read stops the child instead.
#[test]
fn a_parent_whose_marker_cannot_be_read_starts_no_child() {
    let (_home, store) = store();
    let top = forkable_unsaved(&store);
    let path = store.dir(&top).expect("a path").join(UNSAVED_FILE);

    fs::write(&path, "../elsewhere\n").expect("a marker that names no session");
    assert!(matches!(
        store.create_child(&top, 1, new_session("/work")),
        Err(StoreError::Corrupt { .. })
    ));
    assert!(matches!(
        store.fork_below(&top, 1),
        Err(StoreError::Corrupt { .. })
    ));

    fs::remove_file(&path).expect("the marker goes");
    fs::create_dir(&path).expect("something else in its place");
    assert!(matches!(
        store.create_child(&top, 1, new_session("/work")),
        Err(StoreError::Io { .. })
    ));
    assert_eq!(directories(&store), 1, "no child was half made");
}

/// The index is rebuilt from the log, which says nothing of the marker, so the
/// marker has to outlive it.
#[test]
fn the_marker_outlives_an_index_rebuilt_from_the_log() {
    let (_home, store) = store();
    let id = unsaved_run(&store, "/work");
    let dir = store.dir(&id).expect("a path");
    fs::remove_file(dir.join(META_FILE)).ok();

    drop(store.open(&id).expect("the log opens"));

    assert!(dir.join(META_FILE).is_file(), "the index was rebuilt");
    assert_eq!(marker(&dir).as_deref().map(str::trim), Some(id.as_str()));
    assert!(store.list(None).expect("a listing").entries.is_empty());
}

#[test]
fn an_unsaved_run_that_commits_nothing_leaves_nothing() {
    let (home, store) = store();
    drop(
        store
            .create_unsaved(new_session("/work"))
            .expect("a session"),
    );

    assert_eq!(directories(&store), 0);
    assert_eq!(
        fs::read_dir(home.path().join(DELETED_DIR)).map_or(0, Iterator::count),
        0
    );
}

/// A sweep in another process finds this directory by its marker, so it must never
/// see one that is half gone. When it cannot be moved out of the store whole, it
/// is left whole for the sweep.
#[test]
fn an_unsaved_run_that_cannot_be_moved_aside_is_left_whole() {
    let (home, store) = store();
    let open = store
        .create_unsaved(new_session("/work"))
        .expect("a session");
    let dir = open.dir().to_path_buf();
    fs::write(home.path().join(DELETED_DIR), "in the way").expect("a file");

    drop(open);

    assert!(dir.join(LOCK_FILE).is_file());
    assert!(dir.join(UNSAVED_FILE).is_file());
    assert!(dir.join(BLOBS_DIR).is_dir());
}

#[test]
fn a_listing_keeps_unsaved_sessions_apart_from_the_ones_it_shows() {
    let (_home, store) = store();
    let (saved, _) = golden_session(&store);
    let top = unsaved_run(&store, "/work");
    let child = child_of(&store, &top, 1);
    let elsewhere = unsaved_run(&store, "/elsewhere");

    let everywhere = store.list(None).expect("a listing");
    assert_eq!(ids(&everywhere.entries), [saved.as_str()]);
    let mut unsaved = ids(&everywhere.unsaved);
    unsaved.sort_unstable();
    let mut wanted = [top.as_str(), child.as_str(), elsewhere.as_str()];
    wanted.sort_unstable();
    assert_eq!(unsaved, wanted);

    let there = store.list(Some("/elsewhere")).expect("a listing");
    assert!(there.entries.is_empty());
    assert_eq!(ids(&there.unsaved), [elsewhere.as_str()]);
}

#[test]
fn an_unsaved_session_that_cannot_be_read_is_not_reported_as_skipped() {
    let (_home, store) = store();
    let dir = stored_as(&store, "01UNSAVED", Some("01UNSAVED"));
    fs::write(dir.join(EVENTS_FILE), "{nope}\nnope\n").expect("a corrupt log");
    stored_as(&store, "01SAVED", None);

    let listed = store.list(None).expect("a listing");

    assert_eq!(ids(&listed.entries), ["01SAVED"]);
    assert!(listed.skipped.is_empty(), "{:?}", listed.skipped);
    assert!(listed.unsaved.is_empty());
}

/// The marker is a file this store wrote. A link in its place is not one, so it
/// neither hides a saved session nor gets it deleted, and is never followed.
#[test]
fn a_link_in_place_of_the_marker_does_not_make_a_session_unsaved() {
    let (home, store) = store();
    let dir = stored_as(&store, "01SAVED", None);
    let target = home.path().join("target");
    fs::write(&target, "01SAVED").expect("a file");
    std::os::unix::fs::symlink(&target, dir.join(UNSAVED_FILE)).expect("a link");

    assert_eq!(
        ids(&store.list(None).expect("a listing").entries),
        ["01SAVED"]
    );
    assert_eq!(store.unsaved_runs().expect("the runs"), []);
    assert!(
        store
            .create_child(&named("01SAVED"), 1, new_session("/work"))
            .is_err(),
        "a child cannot tell what its parent is"
    );
}

#[test]
fn the_latest_session_is_never_an_unsaved_one() {
    let (_home, store) = store();
    let (saved, _) = golden_session(&store);
    let cwd = store.list(None).expect("a listing").entries[0].cwd.clone();
    let unsaved = store.create_unsaved(new_session(&cwd)).expect("a session");
    let id = unsaved.meta().id;
    append(
        unsaved.dir(),
        &jsonl(&[
            created(&id, &cwd),
            user_at(2, "2099-01-01T00:00:00.000Z", "newest"),
        ]),
    );
    drop(unsaved);

    let (latest, skipped) = store.latest_in(&cwd).expect("the saved one");
    assert_eq!(latest, saved);
    assert!(skipped.is_empty());
}

#[test]
fn a_directory_holding_only_unsaved_sessions_has_nothing_to_resume() {
    let (_home, store) = store();
    let top = unsaved_run(&store, "/work");
    child_of(&store, &top, 1);

    assert!(matches!(
        store.latest_in("/work"),
        Err(StoreError::NothingToResume {
            only_children: false,
            ..
        })
    ));
}

#[test]
fn an_id_or_a_prefix_that_names_only_unsaved_sessions_is_refused() {
    let (_home, store) = store();
    stored_as(&store, "01AAA1", Some("01AAA1"));
    stored_as(&store, "01AAA2", Some("01AAA1"));

    let error = store.resolve("01AAA2").expect_err("not saved");
    assert_eq!(
        error.to_string(),
        "session 01AAA2 is from a run that is not saved"
    );
    assert!(matches!(
        store.resolve("01AAA"),
        Err(StoreError::Unsaved(id)) if id.as_str() == "01AAA1"
    ));
}

#[test]
fn a_prefix_counts_only_the_saved_sessions_it_starts() {
    let (_home, store) = store();
    stored_as(&store, "01AAA1", Some("01AAA1"));
    stored_as(&store, "01AAA2", None);
    assert_eq!(
        store.resolve("01AAA").expect("one saved session").as_str(),
        "01AAA2"
    );

    stored_as(&store, "01AAA3", None);
    let Err(StoreError::Ambiguous { mut matches, .. }) = store.resolve("01AAA") else {
        panic!("two saved sessions are ambiguous");
    };
    matches.sort();
    assert_eq!(matches, [named("01AAA2"), named("01AAA3")]);
}

/// A copy of an unsaved session a person asked for would be a saved one.
#[test]
fn an_unsaved_session_is_not_forked_by_its_id() {
    let (_home, store) = store();
    let top = forkable_unsaved(&store);

    assert!(matches!(
        store.fork(&top, None),
        Err(StoreError::Unsaved(id)) if id == top
    ));
    assert_eq!(directories(&store), 1);
}

#[test]
fn an_unsaved_session_still_opens_by_its_id() {
    let (_home, store) = store();
    let top = unsaved_run(&store, "/work");
    let child = child_of(&store, &top, 1);
    append(
        &store.dir(&top).expect("a path"),
        &jsonl(&[child_spawned(2, &child, ChildKind::Child)]),
    );

    assert_eq!(store.children_of(&top).expect("its children"), [child]);
    assert_eq!(store.committed(&top).expect("its events").len(), 2);
    drop(store.lock_only(&top).expect("its lock"));
    drop(store.open_locked(&top).expect("its index"));
    assert_eq!(store.open(&top).expect("its log").events().len(), 2);
}

#[test]
fn unsaved_runs_groups_every_marked_session_by_the_run_at_the_top() {
    let (_home, store) = store();
    stored_as(&store, "01SAVED", None);
    stored_as(&store, "01TOPA", Some("01TOPA\n"));
    stored_as(&store, "01TOPA-2", Some("01TOPA\n"));
    stored_as(&store, "01TOPA-1", Some("01TOPA\n"));
    stored_as(&store, "01TOPB", Some("01TOPB\n"));

    assert_eq!(
        store.unsaved_runs().expect("the runs"),
        [
            UnsavedRun {
                top: named("01TOPA"),
                members: vec![named("01TOPA-1"), named("01TOPA-2")],
            },
            UnsavedRun {
                top: named("01TOPB"),
                members: Vec::new(),
            },
        ]
    );
}

#[test]
fn an_unsaved_run_whose_top_session_is_gone_is_still_found() {
    let (_home, store) = store();
    stored_as(&store, "01BELOW", Some("01GONE"));

    assert_eq!(
        store.unsaved_runs().expect("the runs"),
        [UnsavedRun {
            top: named("01GONE"),
            members: vec![named("01BELOW")],
        }]
    );
}

#[test]
fn a_marker_that_names_no_session_leaves_its_session_a_run_of_its_own() {
    let (_home, store) = store();
    stored_as(&store, "01EMPTY", Some(""));
    stored_as(&store, "01ESCAPES", Some("../../etc"));
    let dir = stored_as(&store, "01GARBAGE", Some(""));
    fs::write(dir.join(UNSAVED_FILE), b"\xff\xfe").expect("bytes that are no text");

    let runs = store.unsaved_runs().expect("the runs");

    assert_eq!(
        runs,
        ["01EMPTY", "01ESCAPES", "01GARBAGE"].map(|id| UnsavedRun {
            top: named(id),
            members: Vec::new(),
        })
    );
}

/// The walk is over real directories in the store. A log is not opened, so one that
/// will not read hides nothing, and neither a link nor a file is a session.
#[test]
fn unsaved_runs_reads_no_log_and_follows_no_link() {
    let (home, store) = store();
    assert_eq!(store.unsaved_runs().expect("an empty store"), []);

    let dir = stored_as(&store, "01TOP", Some("01TOP"));
    fs::write(dir.join(EVENTS_FILE), "{nope}\nnope\n").expect("a corrupt log");
    let outside = home.path().join("outside");
    fs::create_dir(&outside).expect("a directory");
    fs::write(outside.join(UNSAVED_FILE), "01LINK").expect("a marker");
    std::os::unix::fs::symlink(&outside, store.root().join("01LINK")).expect("a link");
    fs::write(store.root().join("01FILE"), "").expect("a file");

    assert_eq!(
        store.unsaved_runs().expect("the runs"),
        [UnsavedRun {
            top: named("01TOP"),
            members: Vec::new(),
        }]
    );
}

#[test]
fn a_store_that_cannot_be_walked_is_an_error_and_not_no_runs() {
    let home = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(home.path());
    fs::write(store.root(), "not a directory").expect("a file");

    assert!(matches!(store.unsaved_runs(), Err(StoreError::Io { .. })));
}
