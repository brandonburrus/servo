use std::sync::Arc;

use servo_agent_core::{DiscardEvents, OpenSession};
use servo_agent_plugin_sdk::{CommittedPayload, Event, MsgId};

use super::*;
use crate::assemble::tests::new_session;

/// Commit one event to `open`, which makes it a session that was started.
fn started(open: OpenSession) -> (SessionId, Arc<OpenSession>) {
    let open = Arc::new(open);
    let id = open.meta().id;
    let said = CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from("msg_1"),
        content: Vec::new(),
        steered: false,
        queue_id: None,
    };
    open.sink(Arc::new(DiscardEvents))
        .write(Event::committed(1, "2026-12-09T10:00:00.000Z", said))
        .expect("logged");
    (id, open)
}

struct World {
    store: SessionStore,
    home: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let home = tempfile::tempdir().expect("a home");
        Self {
            store: SessionStore::new(home.path()),
            home,
        }
    }

    fn unsaved(&self) -> (SessionId, Arc<OpenSession>) {
        started(
            self.store
                .create_unsaved(new_session("/work"))
                .expect("made"),
        )
    }

    fn below(&self, parent: &SessionId) -> (SessionId, Arc<OpenSession>) {
        let child = self.store.create_child(parent, 1, new_session("/work"));
        started(child.expect("made"))
    }

    fn there(&self, id: &SessionId) -> bool {
        self.store.dir(id).expect("a plain id").exists()
    }
}

#[test]
fn a_run_that_ended_is_deleted_whole_and_a_saved_session_is_not() {
    let world = World::new();
    let (saved, open) = started(world.store.create(new_session("/work")).expect("made"));
    drop(open);
    let (top, open) = world.unsaved();
    let (agent, _) = world.below(&top);
    let (inner, _) = world.below(&agent);
    drop(open);

    assert_eq!(swept(&world.store), Vec::<String>::new());
    assert!([&top, &agent, &inner].iter().all(|id| !world.there(id)));
    assert!(world.there(&saved));
}

/// An agent that has ended has no lock, and its files are still what the run's limits
/// and `agent send` read.
#[test]
fn a_run_that_is_still_going_keeps_the_agents_that_ended() {
    let world = World::new();
    let (top, open) = world.unsaved();
    let (agent, _) = world.below(&top);

    assert_eq!(swept(&world.store), Vec::<String>::new());
    assert!(world.there(&top) && world.there(&agent));
    // The run's own deletion does say that something still holds it.
    assert!(matches!(
        deleted(&world.store, &top, &Given::default()),
        Err(StoreError::SessionLocked { .. })
    ));
    drop(open);
    assert_eq!(
        deleted(&world.store, &top, &Given::default()).expect("deleted"),
        [""; 0]
    );
    assert!(!world.there(&top) && !world.there(&agent));
}

/// Without its top session, a run is still found by what is left of it.
#[test]
fn a_deletion_that_was_cut_short_is_finished() {
    let world = World::new();
    let (top, open) = world.unsaved();
    let (agent, _) = world.below(&top);
    drop(open);
    let locked = world.store.lock_only(&top).expect("locked");
    world.store.remove(locked).expect("removed");

    assert_eq!(swept(&world.store), Vec::<String>::new());
    assert!(!world.there(&agent));
}

/// Going on without the one that is held would leave it with no top session to be
/// judged by.
#[test]
fn a_run_with_a_session_somebody_holds_stays_whole() {
    let world = World::new();
    let (top, open) = world.unsaved();
    let (agent, held) = world.below(&top);
    let (other, _) = world.below(&top);
    drop(open);

    assert_eq!(swept(&world.store), Vec::<String>::new());
    assert!([&top, &agent, &other].iter().all(|id| world.there(id)));
    drop(held);
    swept(&world.store);
    assert!([&top, &agent, &other].iter().all(|id| !world.there(id)));
}

#[test]
fn a_command_that_could_not_be_stopped_is_named_and_the_run_is_still_deleted() {
    let world = World::new();
    let (top, open) = world.unsaved();
    let left = Reaped::Unverified {
        pid: 4242,
        reason: "its start time does not match".to_owned(),
    };
    open.remember_reaped(&[(left, None)]).expect("remembered");
    drop(open);

    let [said] = &swept(&world.store)[..] else {
        panic!("one line");
    };
    assert!(
        said.contains("process 4242: its start time does not match"),
        "{said}"
    );
    assert!(!world.there(&top));
}

/// What cannot be read costs what the log would have named, not the deletion.
#[test]
fn a_run_whose_log_does_not_read_is_deleted() {
    let world = World::new();
    let (top, open) = world.unsaved();
    let log = open.dir().join(servo_agent_core::EVENTS_FILE);
    drop(open);
    std::fs::write(log, "not a log\n").expect("damaged");

    swept(&world.store);
    assert!(!world.there(&top));
}

#[test]
fn a_store_that_cannot_be_read_is_said_and_stops_nothing() {
    let home = tempfile::tempdir().expect("a home");
    std::fs::write(home.path().join("sessions"), "a file").expect("written");
    let said = swept(&SessionStore::new(home.path()));
    assert!(
        matches!(&said[..], [line] if line.contains("could not be deleted")),
        "{said:?}"
    );
}

#[test]
fn a_run_another_process_has_for_a_moment_is_deleted_once_it_lets_go() {
    let world = World::new();
    let (top, open) = world.unsaved();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(open);
        });
        let said = deleted_once_free(&world.store, &top, &Given::default()).expect("deleted");
        assert_eq!(said, Vec::<String>::new());
    });
    assert!(!world.there(&top));
}

#[test]
fn a_run_another_process_keeps_is_an_error_and_stays_whole() {
    let world = World::new();
    let (top, open) = world.unsaved();
    let error = deleted_once_free(&world.store, &top, &Given::default()).expect_err("held");
    assert!(matches!(error, StoreError::SessionLocked { .. }));
    assert!(world.there(&top));
    drop(open);
}

/// A log names what stays in git, and it goes with the session.
#[test]
fn a_deletion_that_fails_still_says_what_was_found() {
    let world = World::new();
    let (top, open) = world.unsaved();
    let left = Reaped::Unverified {
        pid: 4242,
        reason: "its start time does not match".to_owned(),
    };
    open.remember_reaped(&[(left, None)]).expect("remembered");
    drop(open);
    // The session cannot be moved to where it would be deleted.
    std::fs::write(world.home.path().join("deleted"), "a file").expect("written");

    let said = deleted(&world.store, &top, &Given::default()).expect("said");
    let [found, failed] = &said[..] else {
        panic!("{said:?}");
    };
    assert!(found.contains("process 4242"), "{found}");
    assert!(failed.contains("could not be deleted"), "{failed}");
    assert!(world.there(&top));
}

#[test]
fn a_mark_that_names_a_saved_session_does_not_give_it_up() {
    let world = World::new();
    let (saved, open) = started(world.store.create(new_session("/work")).expect("made"));
    drop(open);
    let (top, open) = world.unsaved();
    let dir = world.store.dir(&top).expect("a plain id");
    drop(open);
    std::fs::write(dir.join("unsaved"), format!("{saved}\n")).expect("written");

    assert_eq!(swept(&world.store), Vec::<String>::new());
    assert!(world.there(&saved) && !world.there(&top));
}

#[test]
fn a_branch_is_the_same_one_only_in_the_same_repository() {
    let held = |source: &str, branch: &str| AgentWorktree::new(source, branch, "c0ffee", None);
    let known = [held("/one", "servo/fix")];
    assert!(knows(&known, &held("/one", "servo/fix")));
    assert!(!knows(&known, &held("/two", "servo/fix")));
    assert!(!knows(&known, &held("/one", "servo/other")));
}

/// Such a session is over: it is out of the store, and the next start empties what is
/// left of it. The ones after it go too.
#[cfg(target_os = "macos")]
#[test]
fn a_session_that_left_the_store_does_not_keep_the_others() {
    let world = World::new();
    let (top, open) = world.unsaved();
    let (below, child) = world.below(&top);
    drop((open, child));
    let flag = |flag: &str, path: &std::path::Path| {
        let ran = std::process::Command::new("chflags")
            .arg(flag)
            .arg(path)
            .status();
        assert!(ran.expect("chflags runs").success());
    };
    let locked = |dir: &std::path::Path| dir.join("tmp").join("locked");
    let dir = world.store.dir(&below).expect("a plain id");
    std::fs::create_dir_all(dir.join("tmp")).expect("made");
    std::fs::write(locked(&dir), "").expect("written");
    flag("uchg", &locked(&dir));

    let said = deleted(&world.store, &top, &Given::default()).expect("said");
    flag(
        "nouchg",
        &locked(&world.home.path().join("deleted").join(below.as_str())),
    );
    let [failed] = &said[..] else {
        panic!("{said:?}");
    };
    assert!(failed.contains("could not be deleted"), "{failed}");
    assert!(!world.there(&below) && !world.there(&top));
}
