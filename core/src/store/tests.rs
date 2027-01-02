use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};

use servo_agent_plugin_sdk::protocol::{ForkWorkspace, ForkedFiles};
use servo_agent_plugin_sdk::{CallId, ContentPart, MsgId, PLUGIN_STATE_DIR, TransientPayload};

use super::*;
use crate::events::DiscardEvents;
use crate::title::TITLE_CHARS;

mod chats;
mod deleting;
mod ending;
mod keeping;
mod unsaved;
mod usage;

fn store() -> (tempfile::TempDir, SessionStore) {
    let home = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(home.path());
    (home, store)
}

/// A log of `lines`, written as the store writes it, in a directory of its own.
fn raw_log(text: &[u8]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join(EVENTS_FILE);
    fs::write(&path, text).expect("the log is written");
    (dir, path)
}

fn wanted(seqs: &[u64]) -> std::collections::BTreeSet<u64> {
    seqs.iter().copied().collect()
}

/// The lines asked for come back whole and byte for byte, with what a parse would
/// have dropped, and the ones not asked for do not.
#[test]
fn raw_records_returns_the_wanted_lines_verbatim() {
    let (_dir, path) = raw_log(
        b"{\"seq\":1,\"type\":\"a\"}\n{\"seq\":2,\"type\":\"b\",\"later\":[1, 2]}\n{\"seq\":3,\"type\":\"c\"}\n",
    );
    let found = raw_records(&path, &wanted(&[2, 3])).expect("the log reads");
    assert_eq!(found.lines.len(), 2);
    assert_eq!(
        found.lines[&2].as_ref(),
        "{\"seq\":2,\"type\":\"b\",\"later\":[1, 2]}"
    );
    assert_eq!(found.lines[&3].as_ref(), "{\"seq\":3,\"type\":\"c\"}");
    assert!(found.damaged.is_empty());
}

/// A seq the log does not hold is missing from the answer, and nothing wanted is
/// nothing found: neither is damage.
#[test]
fn raw_records_leaves_out_what_the_log_does_not_hold() {
    let (_dir, path) = raw_log(b"{\"seq\":1}\n");
    let found = raw_records(&path, &wanted(&[1, 7])).expect("the log reads");
    assert_eq!(found.lines.keys().copied().collect::<Vec<_>>(), [1]);
    assert!(found.damaged.is_empty());
    let nothing = raw_records(&path, &wanted(&[])).expect("nothing wanted");
    assert_eq!(nothing, RawRecords::default());
}

/// A log that is not there is an error and not an empty log: the caller holds
/// committed events, so the log was lost, which is not the same as having none.
#[test]
fn raw_records_fails_on_a_log_that_is_not_there() {
    let dir = tempfile::tempdir().expect("temp dir");
    let error =
        raw_records(&dir.path().join("gone.jsonl"), &wanted(&[1])).expect_err("the log is gone");
    assert!(error.to_string().contains("gone.jsonl"), "{error}");
}

/// A write cut off mid-record was never committed, so it is no record and no damage.
#[test]
fn raw_records_skips_a_torn_tail_without_calling_it_damage() {
    let (_dir, path) = raw_log(b"{\"seq\":1}\n{\"seq\":2}\n{\"seq\":3,\"cut\":");
    let found = raw_records(&path, &wanted(&[1, 2, 3])).expect("the log reads");
    assert_eq!(found.lines.keys().copied().collect::<Vec<_>>(), [1, 2]);
    assert!(found.damaged.is_empty());
}

/// A complete line that is not a record is damage, named by its line number, and
/// the records behind it are still found: text that is not JSON, an object with no
/// seq, a JSON array a derived struct would read as a record, a blank line, and a
/// line that is not UTF-8.
#[test]
fn raw_records_names_a_complete_line_that_is_not_a_record() {
    let (_dir, path) = raw_log(
        b"{\"seq\":1}\nnot json at all\n{\"no_seq\":true}\n[7]\n\n{\"seq\":2,\"n\":\"\xff\"}\n{\"seq\":3}\n",
    );
    let found = raw_records(&path, &wanted(&[1, 2, 3, 7])).expect("the log reads");
    assert_eq!(found.damaged, [2, 3, 4, 5, 6]);
    assert_eq!(found.lines.keys().copied().collect::<Vec<_>>(), [1, 3]);
}

/// A seq written twice is ambiguous: the first line is kept, as a fold reads it, and
/// the repeat is named as damage, whether or not that seq was wanted.
#[test]
fn raw_records_names_a_repeated_seq_and_keeps_the_first() {
    let (_dir, path) = raw_log(
        b"{\"seq\":1,\"n\":\"first\"}\n{\"seq\":1,\"n\":\"second\"}\n{\"seq\":2}\n{\"seq\":2}\n",
    );
    let found = raw_records(&path, &wanted(&[1])).expect("the log reads");
    assert_eq!(found.lines[&1].as_ref(), "{\"seq\":1,\"n\":\"first\"}");
    assert_eq!(found.damaged, [2, 4]);
}

/// A very long line comes back whole: nothing on the way caps a record.
#[test]
fn raw_records_returns_a_very_long_line_untruncated() {
    let long = "x".repeat(300_000);
    let line = format!("{{\"seq\":1,\"output\":\"{long}\"}}");
    let (_dir, path) = raw_log(format!("{line}\n").as_bytes());
    let found = raw_records(&path, &wanted(&[1])).expect("the log reads");
    assert_eq!(found.lines[&1].as_ref(), line);
}

/// A link planted where the log should be is not followed, so what it points at is
/// not read: the same open the store reads its own files with.
#[cfg(unix)]
#[test]
fn raw_records_does_not_follow_a_link_planted_in_place_of_the_log() {
    let dir = tempfile::tempdir().expect("temp dir");
    let secret = dir.path().join("secret");
    fs::write(&secret, b"{\"seq\":1,\"leak\":true}\n").expect("a file");
    let path = dir.path().join(EVENTS_FILE);
    std::os::unix::fs::symlink(&secret, &path).expect("a link");
    assert!(raw_records(&path, &wanted(&[1])).is_err());
}

/// A session directory with no handle on it: what a process killed before
/// its first turn leaves behind, and what `create` no longer leaves — a
/// handle that commits nothing takes its directory with it when it closes.
fn leftover(store: &SessionStore) -> (SessionId, PathBuf) {
    let id = crate::id::new_session_id();
    let dir = store.dir(&id).expect("a session path");
    fs::create_dir_all(&dir).expect("a session directory");
    (id, dir)
}

fn new_session(cwd: &str) -> NewSession {
    NewSession {
        cwd: cwd.to_owned(),
        model: "m".to_owned(),
        provider: "p".to_owned(),
        api: "chat_completions".to_owned(),
        servo_version: "0.0.0".to_owned(),
    }
}

fn created(id: &SessionId, cwd: &str) -> Event {
    spawned(id, cwd, None, 0)
}

fn spawned(id: &SessionId, cwd: &str, parent: Option<&SessionId>, depth: u8) -> Event {
    Event::committed(
        1,
        "2026-12-09T10:00:00.000Z",
        CommittedPayload::SessionCreated {
            system_prompt_layout: None,
            schema_version: 1,
            session_id: id.clone(),
            parent_id: parent.cloned(),
            depth,
            cwd: cwd.to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "none".to_owned(),
            servo_version: "0.0.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            reasoning_effort: None,
            forked_from: None,
            automation: None,
            purpose: None,
            handed_off_from: None,
            source: None,
            chat: false,
        },
    )
}

fn user(seq: u64, text: &str) -> Event {
    user_at(seq, "2026-12-09T10:00:01.000Z", text)
}

fn user_at(seq: u64, at: &str, text: &str) -> Event {
    Event::committed(
        seq,
        at,
        CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from(format!("msg_{seq}")),
            content: vec![ContentPart::Text {
                text: text.to_owned(),
            }],
            steered: false,
            queue_id: None,
        },
    )
}

fn append(dir: &Path, lines: &[u8]) {
    let path = dir.join(EVENTS_FILE);
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .open(&path)
        .expect("open log");
    file.write_all(lines).expect("write log");
}

fn jsonl(events: &[Event]) -> Vec<u8> {
    let mut out = Vec::new();
    for event in events {
        out.extend_from_slice(serde_json::to_string(event).expect("encode").as_bytes());
        out.push(b'\n');
    }
    out
}

fn child_spawned(seq: u64, child: &SessionId, kind: servo_agent_plugin_sdk::ChildKind) -> Event {
    Event::committed(
        seq,
        "2026-12-09T10:00:02.000Z",
        CommittedPayload::ChildSpawned {
            child_id: child.clone(),
            kind,
            spec: servo_agent_plugin_sdk::ChildSpawnSpec::new("look around"),
            agent_id: None,
        },
    )
}

fn named(name: &str) -> SessionId {
    SessionId::from(name.to_owned())
}

/// The parent's log is the only place the link to a child is written down, so
/// a resume that has to settle what the child left running reads it from here,
/// in the order the children were started.
#[test]
fn a_session_names_the_children_it_started_in_the_order_it_started_them() {
    use servo_agent_plugin_sdk::ChildKind::Child;
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(
        &dir,
        &jsonl(&[
            created(&id, "/work"),
            child_spawned(2, &named("child_b"), Child),
            user(3, "carry on"),
            child_spawned(4, &named("child_a"), Child),
        ]),
    );

    assert_eq!(
        store.children_of(&id).expect("the log reads"),
        [named("child_b"), named("child_a")]
    );
}

/// A fork is an independent session seeded from a transcript, not work the
/// parent is waiting on, so no resume of the parent settles it.
#[test]
fn a_fork_is_not_one_of_the_children() {
    use servo_agent_plugin_sdk::ChildKind::{Child, Fork};
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(
        &dir,
        &jsonl(&[
            created(&id, "/work"),
            child_spawned(2, &named("forked"), Fork),
            child_spawned(3, &named("child_a"), Child),
        ]),
    );

    assert_eq!(
        store.children_of(&id).expect("the log reads"),
        [named("child_a")]
    );
}

/// A user fork copies its source's log, `child.spawned` records included, and
/// they stay history: the sessions they name belong to the source, so they are
/// the source's to settle. A fork that claimed them would stop what the
/// source's children left running and write the verdict into a log that was
/// never waiting on them.
#[test]
fn a_fork_does_not_claim_the_children_its_source_started() {
    use servo_agent_plugin_sdk::ChildKind::Child;
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    append(&dir, &jsonl(&[child_spawned(11, &named("child_a"), Child)]));
    let forked = store.fork(&source, None).expect("a fork of the whole log");

    assert_eq!(
        store.children_of(&source).expect("the source's log reads"),
        [named("child_a")]
    );
    assert_eq!(
        store.children_of(&forked.id).expect("the fork's log reads"),
        []
    );
}

/// A plugin's state describes the session it was made in, so a fork starts without it:
/// it has none of its source's restore points to undo to.
#[test]
fn a_fork_starts_with_none_of_its_sources_plugin_state() {
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    let restore_points = dir.join(PLUGIN_STATE_DIR).join("checkpoints/repo");
    fs::create_dir_all(&restore_points).expect("a plugin's state");
    fs::write(restore_points.join("HEAD"), "ref: refs/heads/main\n").expect("a restore point");

    let forked = store.fork(&source, None).expect("a fork of the whole log");

    let own = store.dir(&forked.id).expect("the fork's directory");
    assert!(own.join(EVENTS_FILE).is_file());
    assert!(!own.join(PLUGIN_STATE_DIR).exists());
    assert!(
        restore_points.join("HEAD").is_file(),
        "the source keeps its own"
    );
}

/// A plugin opens a session for something, and a fork is one that the user made.
#[test]
fn a_fork_is_not_for_what_its_source_was_opened_for() {
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    let log = fs::read_to_string(dir.join(EVENTS_FILE)).expect("the log");
    let for_review = log.replacen("\"depth\":0", "\"depth\":0,\"purpose\":\"review\"", 1);
    fs::write(dir.join(EVENTS_FILE), for_review).expect("the log");
    let purpose =
        |id: &SessionId| crate::session::recorded_purpose(store.open(id).expect("opens").events());
    assert_eq!(purpose(&source).as_deref(), Some("review"));

    let forked = store.fork(&source, None).expect("a fork");

    assert_eq!(purpose(&forked.id), None);
}

/// What the fork spawns after the cut is its own: the cut is where its history
/// ends, not where its children stop counting.
#[test]
fn a_fork_names_the_children_it_started_itself() {
    use servo_agent_plugin_sdk::ChildKind::Child;
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    append(&dir, &jsonl(&[child_spawned(11, &named("child_a"), Child)]));
    let forked = store.fork(&source, None).expect("a fork of the whole log");
    let own = store.dir(&forked.id).expect("the fork's directory");
    append(&own, &jsonl(&[child_spawned(12, &named("child_b"), Child)]));

    assert_eq!(
        store.children_of(&forked.id).expect("the fork's log reads"),
        [named("child_b")]
    );
}

/// A log whose first record will not read cannot say it was a fork, and
/// leaving a running child unsettled costs more than looking at one twice, so
/// it keeps naming every child it can read.
#[test]
fn a_log_whose_first_record_will_not_read_names_every_child() {
    use servo_agent_plugin_sdk::ChildKind::Child;
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(&dir, b"not json at all\n");
    append(&dir, &jsonl(&[child_spawned(2, &named("child_a"), Child)]));

    assert_eq!(
        store.children_of(&id).expect("the log reads"),
        [named("child_a")]
    );
}

/// A hand-edited or doubly written log can name one child twice, and a child
/// settled twice would be locked twice by the same process.
#[test]
fn a_child_named_twice_is_listed_once() {
    use servo_agent_plugin_sdk::ChildKind::Child;
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(
        &dir,
        &jsonl(&[
            created(&id, "/work"),
            child_spawned(2, &named("child_a"), Child),
            child_spawned(3, &named("child_b"), Child),
            child_spawned(4, &named("child_a"), Child),
        ]),
    );

    assert_eq!(
        store.children_of(&id).expect("the log reads"),
        [named("child_a"), named("child_b")]
    );
}

/// The session a crash killed is the one whose log ends in a half-written
/// line, and its children are exactly what a resume has to find.
#[test]
fn a_torn_last_line_does_not_hide_the_children_before_it() {
    use servo_agent_plugin_sdk::ChildKind::Child;
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(
        &dir,
        &jsonl(&[
            created(&id, "/work"),
            child_spawned(2, &named("child_a"), Child),
        ]),
    );
    append(
        &dir,
        b"{\"seq\":3,\"type\":\"child.spawned\",\"child_id\":\"child_b",
    );

    assert_eq!(
        store.children_of(&id).expect("the log reads"),
        [named("child_a")]
    );
}

/// A complete line that does not parse fails an `open`, but it says nothing
/// about the children around it, which may be the ones still running.
#[test]
fn a_corrupt_line_does_not_hide_the_children_after_it() {
    use servo_agent_plugin_sdk::ChildKind::Child;
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(&dir, &jsonl(&[created(&id, "/work")]));
    append(
        &dir,
        b"{\"seq\":2,\"type\":\"user.message\"}\nnot json at all\n",
    );
    append(&dir, &jsonl(&[child_spawned(5, &named("child_a"), Child)]));

    assert_eq!(
        store.children_of(&id).expect("the log reads"),
        [named("child_a")]
    );
}

/// A session that never wrote a log started nothing, which is an answer and
/// not a failure.
#[test]
fn a_session_with_no_log_has_no_children() {
    let (_home, store) = store();
    let (id, _dir) = leftover(&store);

    assert_eq!(store.children_of(&id).expect("no log is no children"), []);
}

/// An id that is not a plain directory name names nothing the store may
/// read, the same as it does everywhere else.
#[test]
fn an_id_that_is_not_a_plain_name_has_no_children_to_read() {
    let (_home, store) = store();

    assert!(matches!(
        store.children_of(&named("../elsewhere")),
        Err(StoreError::InvalidId(_))
    ));
}

/// A log that exists and cannot be read is not the same as no log: saying
/// there were no children would let a resume skip work it could not see.
#[test]
fn a_log_that_cannot_be_read_is_an_error_and_not_no_children() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    fs::create_dir(dir.join(EVENTS_FILE)).expect("a log that is a directory");

    assert!(matches!(store.children_of(&id), Err(StoreError::Io { .. })));
}

/// A resume that holds only a directory still has to say which session it is
/// about to read the children of.
#[test]
fn a_locked_directory_says_which_session_it_holds() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    let locked = store.lock_only(&id).expect("the lock");

    assert_eq!(locked.id(), &id);
    assert_eq!(locked.dir(), dir.as_path());
}

#[test]
fn a_prefix_names_the_one_session_it_starts() {
    let (_home, store) = store();
    let (id, _dir) = leftover(&store);
    let prefix = &id.as_str()[..8];
    for typed in [prefix.to_owned(), prefix.to_lowercase()] {
        assert_eq!(store.resolve(&typed).expect("one match"), id, "{typed}");
    }
    let other = format!("{}!", prefix.to_lowercase());
    assert!(matches!(
        store.resolve(&other),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn a_prefix_that_names_two_sessions_is_refused() {
    let (_home, store) = store();
    fs::create_dir_all(store.root()).expect("a store root");
    for name in ["01A-first", "01A-second"] {
        fs::create_dir(store.root().join(name)).expect("a session directory");
    }
    for prefix in ["01A", "01a"] {
        assert!(
            matches!(store.resolve(prefix), Err(StoreError::Ambiguous { .. })),
            "an ambiguous prefix names no session"
        );
    }
    assert!(matches!(store.resolve("01B"), Err(StoreError::NotFound(_))));
}

#[test]
fn an_unstarted_session_is_neither_listed_nor_resumable() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let id = open.meta().id.clone();
    let dir = open.dir().to_path_buf();

    // Nothing is published until the session commits `session.created`: a
    // crash or a failed provider here must not leave an empty session that
    // a flag-free resume would pick over the real latest one.
    assert!(!dir.join(META_FILE).exists());
    assert!(!dir.join(EVENTS_FILE).exists());
    assert!(store.list(None).expect("list").entries.is_empty());
    assert!(matches!(
        store.latest_in("/work"),
        Err(StoreError::NothingToResume { .. })
    ));

    // Closing it leaves nothing behind: no directory to list, nothing to
    // resume, and no debris for `session ls` to explain away later.
    drop(open);
    assert!(!dir.exists());
    assert!(matches!(store.open(&id), Err(StoreError::NotFound(_))));

    // A directory a killed process left with no log at all is the same
    // thing, and resume says so instead of reporting it as missing.
    let (id, dir) = leftover(&store);
    match store.open(&id) {
        Err(StoreError::NotInitialized(not_initialized)) => assert_eq!(not_initialized, id),
        other => panic!("expected NotInitialized, got {other:?}"),
    }
    assert!(store.list(None).expect("list").entries.is_empty());
    assert!(!dir.join(META_FILE).exists());
}

/// A session a resume opened and could not read is one to recover, not one
/// to delete: the log is what is missing, and the blobs and captured outputs
/// beside it are still there to be found.
#[test]
fn a_session_a_resume_opened_survives_a_log_that_will_not_read() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let dir = open.dir().to_path_buf();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    drop(events);
    drop(open);

    // What a capture leaves: the log is gone, what it referred to is not.
    let kept = dir.join("captured.txt");
    fs::write(&kept, b"the output").expect("a captured file");
    fs::remove_file(dir.join(EVENTS_FILE)).expect("lose the log");

    // Reading the session is where the missing log surfaces, and what found
    // it takes nothing with it.
    let locked = store.lock_only(&id).expect("the lock comes back");
    let scanned = locked.into_session();
    assert!(
        matches!(scanned, Err(StoreError::NotInitialized(_))),
        "{scanned:?}"
    );
    assert!(kept.exists(), "the failure took no directory");
}

#[test]
fn a_created_session_is_readable_once_its_created_event_is_logged() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");

    // The first committed event is what makes the session discoverable.
    let listed = store.list(None).expect("list");
    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.entries[0].id, id);
    assert_eq!(store.latest_in("/work").expect("latest").0, id);

    drop(events);
    drop(open);
    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.meta().cwd, "/work");
    assert_eq!(reopened.meta().model, "m");
    assert_eq!(reopened.events().len(), 1);
    assert_eq!(reopened.dropped_bytes(), 0);
}

#[test]
fn a_missing_session_is_not_found() {
    let (_home, store) = store();
    match store.open(&SessionId::from("nope")) {
        Err(StoreError::NotFound(id)) => assert_eq!(id.as_str(), "nope"),
        other => panic!("expected NotFound, got {other:?}"),
    }
}

#[test]
fn a_second_writer_is_told_who_has_the_session() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");

    match store.open(&id) {
        Err(StoreError::SessionLocked { pid, .. }) => {
            assert_eq!(pid, Some(std::process::id()));
        }
        other => panic!("expected Locked, got {other:?}"),
    }
    // The sink still appends, so it holds the lock: releasing every other
    // handle is not enough for a second process to open the log.
    drop(open);
    assert!(matches!(
        store.open(&id),
        Err(StoreError::SessionLocked { .. })
    ));
    // The lock is not sticky: closing the sink frees it.
    drop(events);
    store.open(&id).expect("open after release");
}

#[test]
fn the_holder_of_an_open_session_is_named_and_a_closed_one_has_none() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    assert_eq!(store.holder(&id).expect("probe"), Some(std::process::id()));
    // The probe takes nothing, so a second probe answers the same.
    assert_eq!(store.holder(&id).expect("probe"), Some(std::process::id()));
    drop(open);
    drop(events);
    assert_eq!(store.holder(&id).expect("probe"), None);
    // Nor does a probe of a free session leave it locked behind itself.
    store.open(&id).expect("open after probe");
}

#[test]
fn releasing_a_session_clears_the_pid_from_its_lock() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    let dir = store.dir(&id).expect("dir");
    let lock = dir.join(LOCK_FILE);
    assert_eq!(
        fs::read_to_string(&lock).expect("pid while held").trim(),
        std::process::id().to_string()
    );

    drop(open);
    drop(events);
    assert_eq!(fs::read_to_string(&lock).expect("cleared lock"), "");
    assert_eq!(store.holder(&id).expect("probe"), None);

    // A pid left behind by a crash is replaced while the next holder owns
    // the lock and cleared again when that holder lets it go.
    fs::write(&lock, "999999").expect("stale pid");
    let reopened = Arc::new(store.open(&id).expect("open"));
    assert_eq!(store.holder(&id).expect("probe"), Some(std::process::id()));
    drop(reopened);
    assert_eq!(fs::read_to_string(&lock).expect("cleared lock"), "");
}

#[test]
fn the_holder_of_a_session_that_does_not_exist_is_an_error() {
    let (_home, store) = store();
    match store.holder(&SessionId::from("nope")) {
        Err(StoreError::NotFound(id)) => assert_eq!(id.as_str(), "nope"),
        other => panic!("expected NotFound, got {other:?}"),
    }
}

#[test]
fn a_session_whose_lock_file_is_gone_has_no_holder() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    let dir = store.dir(&id).expect("dir");
    drop(open);
    drop(events);
    std::fs::remove_file(dir.join(LOCK_FILE)).expect("remove lock");
    assert_eq!(store.holder(&id).expect("probe"), None);
}

#[test]
fn an_id_that_is_not_a_plain_name_is_rejected() {
    let (home, store) = store();
    // A directory the store must not touch, reachable through `..`.
    let outside = home.path().join("outside");
    fs::create_dir_all(&outside).expect("outside dir");
    fs::write(outside.join(EVENTS_FILE), b"precious\n").expect("outside log");

    let absolute = outside.display().to_string();
    for id in ["", ".", "..", "../outside", &absolute, "a/b"] {
        match store.open(&SessionId::from(id)) {
            Err(StoreError::InvalidId(rejected)) => assert_eq!(rejected.as_str(), id),
            other => panic!("expected InvalidId for {id:?}, got {other:?}"),
        }
    }
    // Rejected before the filesystem was touched.
    assert_eq!(
        fs::read(outside.join(EVENTS_FILE)).expect("outside log"),
        b"precious\n"
    );
    assert!(!outside.join(META_FILE).exists());
    assert!(!store.root().join("outside").exists());
}

#[test]
fn a_torn_final_line_is_dropped_and_counted() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    let good = jsonl(&[created(&id, "/work"), user(2, "hello")]);
    let torn = br#"{"seq":3,"ts":"2026-12-09T10:00:02.000Z","type":"user.mess"#;
    append(&dir, &good);
    append(&dir, torn);

    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.events().len(), 2);
    assert_eq!(reopened.dropped_bytes(), torn.len() as u64);
    drop(reopened);

    // The torn bytes are gone from the file, not merely ignored.
    let log = fs::read_to_string(dir.join(EVENTS_FILE)).expect("read log");
    assert_eq!(log.len(), good.len());
}

#[test]
fn a_truncated_tail_is_recorded_in_the_session_directory() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    let good = jsonl(&[created(&id, "/work")]);
    let torn = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
    append(&dir, &good);
    append(&dir, torn);
    assert!(!dir.join(DROPPED_FILE).exists());

    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.dropped_bytes(), torn.len() as u64);
    // The tail is truncated away, so the record keeps the cost and drops
    // the identity: a second tear at the same offset has to count again.
    let recorded = fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar");
    assert_eq!(recorded, format!("{}\n", torn.len()));
    drop(reopened);

    // The warning outlives the process that made it: an open that drops
    // nothing new still reports what the log has lost.
    let again = Arc::new(store.open(&id).expect("open"));
    assert_eq!(again.dropped_bytes(), torn.len() as u64);

    // The count goes away once the resume that reports it is in the log.
    let events = again.sink(Arc::new(DiscardEvents));
    events
        .write(Event::committed(
            2,
            "2026-12-09T10:00:02.000Z",
            CommittedPayload::SessionResumed {
                system_prompt_layout: None,
                schema_version: servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION,
                recovered_events: 1,
                dropped_bytes: torn.len() as u64,
                servo_version: "0.0.0".to_owned(),
                system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("abc"),
                system_prompt_blob: BlobRef::new("sha256:abc"),
                model: None,
                provider: None,
                reasoning_effort: None,
                executor: None,
            },
        ))
        .expect("write");
    assert!(!dir.join(DROPPED_FILE).exists());
    drop(events);
    drop(again);

    let third = store.open(&id).expect("open");
    assert_eq!(third.dropped_bytes(), 0);
}

#[test]
fn drops_from_two_opens_add_up_without_double_counting() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    let good = jsonl(&[created(&id, "/work")]);
    append(&dir, &good);
    let first = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
    append(&dir, first);
    let opened = store.open(&id).expect("open");
    assert_eq!(opened.dropped_bytes(), first.len() as u64);
    // A process that dies here leaves the first count behind.
    drop(opened);

    let second = br#"{"seq":3,"ts":"2026-12-09T10:00:02.000Z","type":"turn.st"#;
    append(&dir, second);
    let reopened = store.open(&id).expect("open");
    let total = (first.len() + second.len()) as u64;
    assert_eq!(reopened.dropped_bytes(), total);
    assert_eq!(
        fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar"),
        format!("{total}\n")
    );
    drop(reopened);

    // Reopening adds nothing, so it reports the same total rather than the
    // sidecar plus what it dropped again.
    let last = store.open(&id).expect("open");
    assert_eq!(last.dropped_bytes(), total);
}

#[test]
fn a_truncated_tail_leaves_a_total_and_no_identity_behind() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    let good = jsonl(&[created(&id, "/work")]);
    let torn = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
    append(&dir, &good);
    append(&dir, torn);

    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.dropped_bytes(), torn.len() as u64);
    // The truncated log still explains what it cost, but the record no
    // longer names a tail: this one is gone from the file, and an identity
    // left naming it would swallow the next tear of the same size.
    let recorded = fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar");
    assert_eq!(recorded, format!("{}\n", torn.len()));
    assert_eq!(
        fs::metadata(dir.join(EVENTS_FILE)).expect("stat").len(),
        good.len() as u64
    );
    drop(reopened);

    // The tail is gone, so this scan drops nothing, yet it still reports
    // what the truncation cost.
    let again = store.open(&id).expect("open");
    assert_eq!(again.dropped_bytes(), torn.len() as u64);
}

#[test]
fn a_scan_retried_after_its_record_does_not_count_the_same_tail_twice() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    let good = jsonl(&[created(&id, "/work")]);
    let torn = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
    append(&dir, &good);
    append(&dir, torn);

    // What a scan writes before truncating, left behind by a process that
    // died before it could truncate.
    write_dropped(
        &dir,
        DroppedRecord {
            tail_at: Some(good.len() as u64),
            tail_len: torn.len() as u64,
            total: torn.len() as u64,
        },
    )
    .expect("record the tail");

    // The tail is still there, but the record already accounts for it.
    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.dropped_bytes(), torn.len() as u64);
    // The retry still finishes the truncation the first scan never reached.
    assert_eq!(
        fs::metadata(dir.join(EVENTS_FILE)).expect("stat").len(),
        good.len() as u64
    );
    drop(reopened);

    let again = store.open(&id).expect("open");
    assert_eq!(again.dropped_bytes(), torn.len() as u64);
    // The retried scan truncated the tail it recognised, so the record it
    // leaves no longer names it either.
    assert_eq!(
        fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar"),
        format!("{}\n", torn.len())
    );
}

#[test]
fn a_second_tear_of_the_same_length_at_the_same_offset_still_counts() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    // Two different torn writes that are the same 26 bytes long: after the
    // first is truncated, the second lands at the same offset with the same
    // length, which is exactly the shape a record still naming the first
    // would mistake for it.
    let first = br#"{"seq":2,"torn":"aaaaaaaaa"#;
    let second = br#"{"seq":3,"torn":"bbbbbbbbb"#;
    assert_eq!(first.len(), 26);
    assert_eq!(second.len(), 26);

    let good = jsonl(&[created(&id, "/work")]);
    append(&dir, &good);
    append(&dir, first);
    let opened = store.open(&id).expect("open");
    assert_eq!(opened.dropped_bytes(), 26);
    drop(opened);

    assert_eq!(
        fs::metadata(dir.join(EVENTS_FILE)).expect("stat").len(),
        good.len() as u64
    );
    append(&dir, second);
    let reopened = store.open(&id).expect("open");
    // Two separate 26-byte losses, not one counted twice.
    assert_eq!(reopened.dropped_bytes(), 52);
    assert_eq!(
        fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar"),
        "52\n"
    );
}

#[test]
fn a_stale_tail_identity_does_not_hide_the_tear_it_would_name() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    let good = jsonl(&[created(&id, "/work")]);
    append(&dir, &good);
    // What an earlier build, or a scan that died after truncating, can
    // leave: a record naming a tail the log no longer holds.
    write_dropped(
        &dir,
        DroppedRecord {
            tail_at: Some(good.len() as u64),
            tail_len: 26,
            total: 26,
        },
    )
    .expect("stale record");

    // Nothing was dropped here, but the identity names a tail that is not
    // there, so it is cleared while the total stays.
    let opened = store.open(&id).expect("open");
    assert_eq!(opened.dropped_bytes(), 26);
    assert_eq!(
        fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar"),
        "26\n"
    );
    drop(opened);

    // A genuinely new tear of that length at that offset now counts.
    append(&dir, br#"{"seq":2,"torn":"aaaaaaaaa"#);
    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.dropped_bytes(), 52);
}

#[test]
fn a_legacy_dropped_record_counts_its_own_total_and_the_tail_it_finds() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    let good = jsonl(&[created(&id, "/work")]);
    let torn = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
    append(&dir, &good);
    append(&dir, torn);
    // A record from before the tail was named: it knows how much was lost
    // but not which tail it counted, so this scan's tail is new to it.
    fs::write(dir.join(DROPPED_FILE), "7\n").expect("legacy record");

    let total = 7 + torn.len() as u64;
    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.dropped_bytes(), total);
    // Its total is carried forward; the tail it just truncated is not named
    // any more, for the same reason a record this build writes is not.
    let recorded = fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar");
    assert_eq!(recorded, format!("{total}\n"));
}

#[test]
fn a_corrupt_dropped_record_reads_as_nothing_dropped() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    append(&dir, &jsonl(&[created(&id, "/work")]));
    fs::write(dir.join(DROPPED_FILE), "not a count\n").expect("corrupt record");
    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.dropped_bytes(), 0);
    drop(reopened);

    // The lost count costs the old total, not the tail this scan can still
    // measure for itself.
    let torn = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
    append(&dir, torn);
    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.dropped_bytes(), torn.len() as u64);
}

#[test]
fn an_parsable_prefix_at_eof_is_dropped_too() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    // A whole event with no newline: the write that finished early.
    let line = jsonl(&[created(&id, "/work")]);
    let trimmed = line.len() - 1;
    append(&dir, &line);
    append(&dir, &line[..trimmed]);

    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.events().len(), 1);
    assert_eq!(reopened.dropped_bytes(), trimmed as u64);
}

#[test]
fn duplicate_or_missing_sequence_numbers_are_corrupt() {
    let (_home, store) = store();
    for (label, events, expected) in [
        (
            "duplicate",
            vec![
                created(&SessionId::from("dup"), "/work"),
                user(2, "one"),
                user(2, "two"),
            ],
            "line 3: seq 2 follows 2, expected 3",
        ),
        (
            "gap",
            vec![
                created(&SessionId::from("gap"), "/work"),
                user(3, "skipped"),
            ],
            "line 2: seq 3 follows 1, expected 2",
        ),
    ] {
        let id = SessionId::from(label);
        let dir = store.dir(&id).expect("a session path");
        fs::create_dir_all(&dir).expect("session dir");
        append(&dir, &jsonl(&events));
        match store.open(&id) {
            Err(StoreError::Corrupt { reason, .. }) => assert_eq!(reason, expected, "{label}"),
            other => panic!("expected Corrupt for {label}, got {other:?}"),
        }
    }

    let id = SessionId::from("missing");
    let dir = store.dir(&id).expect("a session path");
    fs::create_dir_all(&dir).expect("session dir");
    let mut missing = serde_json::to_value(created(&id, "/work")).expect("event");
    missing.as_object_mut().expect("object").remove("seq");
    let mut log = serde_json::to_vec(&missing).expect("encode");
    log.push(b'\n');
    append(&dir, &log);
    match store.open(&id) {
        Err(StoreError::Corrupt { reason, .. }) => {
            assert_eq!(reason, "line 1: committed record has no seq");
        }
        other => panic!("expected Corrupt for missing seq, got {other:?}"),
    }
}

#[test]
fn a_log_cut_at_any_byte_keeps_only_the_whole_events_before_it() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    let events = [created(&id, "/work"), user(2, "hello"), user(3, "again")];
    let log = jsonl(&events);
    // Where each event's line ends, so a byte offset maps to a count.
    let mut ends = Vec::new();
    let mut at = 0;
    for event in &events {
        at += serde_json::to_string(event).expect("encode").len() + 1;
        ends.push(at);
    }

    // Every cut a crash could leave behind, not a sample of them.
    for cut in 0..=log.len() {
        let path = dir.join(EVENTS_FILE);
        fs::write(&path, &log[..cut]).expect("write the cut log");

        let (read, dropped) = truncate(&dir, read_log(&dir).expect("read")).expect("scan");
        let whole = ends.iter().filter(|end| **end <= cut).count();
        let kept = if whole == 0 { 0 } else { ends[whole - 1] };
        assert_eq!(read.len(), whole, "cut at {cut}");
        assert_eq!(dropped as usize, cut - kept, "cut at {cut}");
        // The torn tail is gone from the file, so the next reader agrees.
        let len = fs::metadata(&path).expect("stat the log").len() as usize;
        assert_eq!(len, kept, "cut at {cut}");
    }
}

#[test]
fn a_listing_leaves_a_torn_log_alone() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    // A session whose log ends mid-line, which is what a listing sees when
    // a process died before its first index write. It holds no lock, so the
    // writer may still be there; dropping the tail is the lock holder's job.
    let torn = jsonl(&[created(&id, "/work"), user(2, "hello")]);
    let cut = torn.len() - 5;
    append(&dir, &torn[..cut]);

    let listed = store.list(None).expect("list");
    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.entries[0].cwd, "/work");
    assert!(listed.skipped.is_empty());
    assert_eq!(
        fs::metadata(dir.join(EVENTS_FILE)).expect("stat").len(),
        cut as u64
    );
    // A listing writes nothing, not even the entry it reconstructed.
    assert!(!dir.join(META_FILE).exists());

    // Opening it does repair it, and says what the repair cost: the whole
    // unparsable line, not just the bytes the crash swallowed.
    let second = serde_json::to_string(&user(2, "hello"))
        .expect("encode")
        .len()
        + 1;
    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.events().len(), 1);
    assert_eq!(reopened.dropped_bytes(), (second - 5) as u64);
}

#[test]
fn a_listing_skips_a_session_it_cannot_read() {
    let (_home, store) = store();

    let (good_id, good_dir) = leftover(&store);
    append(
        &good_dir,
        &jsonl(&[created(&good_id, "/work"), user(2, "the readable one")]),
    );

    let (broken_id, broken_dir) = leftover(&store);
    // A complete line no reader understands, with no cache to read instead:
    // the one shape a listing has to read and cannot.
    append(&broken_dir, b"{\"seq\":1,\"type\":\"user.message\"}\n");

    let listed = store.list(None).expect("list");
    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.entries[0].id, good_id);
    assert_eq!(listed.skipped.len(), 1);
    assert_eq!(listed.skipped[0].id, broken_id);
    assert!(matches!(
        listed.skipped[0].error,
        StoreError::Corrupt { .. }
    ));
    assert!(
        listed.skipped[0].to_string().contains(broken_id.as_str()),
        "{}",
        listed.skipped[0]
    );

    // The newest session `--resume` can actually continue is what it gets,
    // together with the one it had to pass over: the pair is what lets the
    // caller warn that the newest session may have been bypassed.
    let (latest, bypassed) = store.latest_in("/work").expect("latest");
    assert_eq!(latest, good_id);
    assert_eq!(bypassed.len(), 1);
    assert_eq!(bypassed[0].id, broken_id);
    assert!(matches!(bypassed[0].error, StoreError::Corrupt { .. }));

    // Opening the broken one is still a hard error, not a silent skip.
    assert!(matches!(
        store.open(&broken_id),
        Err(StoreError::Corrupt { .. })
    ));
}

/// The checked-in v0.9.0 log still opens, rebuilds the same metadata, and
/// forks with every untouched record copied byte-for-byte.
#[test]
fn a_golden_log_from_a_shipped_release_reads_and_forks() {
    let (_home, store) = store();
    let (id, _dir) = golden_session(&store);
    let opened = store.open(&id).expect("open the golden log");
    assert_eq!(opened.meta().cwd, "/work");
    assert_eq!(opened.meta().title.as_deref(), Some("Golden log"));
    assert_eq!(opened.meta().status, SessionStatus::Idle);
    assert_eq!(opened.events().len(), 7);

    let forked = store.fork(&id, None).expect("fork the golden log");
    let fork_dir = store.dir(&forked.id).expect("fork path");
    let source_lines: Vec<&[u8]> = GOLDEN_V0_9_0.split_inclusive(|b| *b == b'\n').collect();
    let fork_log = fs::read(fork_dir.join(EVENTS_FILE)).expect("fork log");
    let fork_records: Vec<&[u8]> = fork_log.split_inclusive(|b| *b == b'\n').collect();
    assert_eq!(fork_records.len(), source_lines.len());
    assert_ne!(
        fork_records[0], source_lines[0],
        "only session.created is rewritten"
    );
    assert_eq!(
        &fork_records[1..],
        &source_lines[1..],
        "untouched records stay verbatim"
    );
    assert_eq!(
        fork_log[fork_records[0].len()..].to_vec(),
        GOLDEN_V0_9_0[source_lines[0].len()..].to_vec()
    );
    let fork_meta = store.open(&forked.id).expect("open fork").meta().clone();
    assert_eq!(fork_meta.forked_from.as_ref(), Some(&forked.from));
    assert_eq!(forked.from.turn, 1);
    assert_eq!(forked.from.seq, 7);
    assert_eq!(forked.from.session_id, id);
    assert!(
        fork_dir.join(BLOBS_DIR).join("a".repeat(64)).is_file(),
        "the blob the copied header cites is in the fork"
    );
}

/// The log a v0.10.0 binary wrote: its schema v1 spellings (`warning`,
/// `raw_blob`, a `model.response` with `text`) read as this build's events,
/// and a fork copies them and the replies they cite.
#[test]
fn a_golden_log_from_v0_10_0_reads_and_forks() {
    let (_home, store) = store();
    let (id, dir) = golden_session(&store);
    fs::write(dir.join(EVENTS_FILE), GOLDEN_V0_10_0).expect("a log");
    let replies = ["b".repeat(64), "c".repeat(64), "d".repeat(64)];
    for reply in &replies {
        fs::write(dir.join(BLOBS_DIR).join(reply), "a reply").expect("a blob");
    }

    let opened = store.open(&id).expect("open the golden log");
    assert_eq!(opened.meta().cwd, "/work");
    assert_eq!(opened.meta().title.as_deref(), Some("Golden log"));
    assert_eq!(opened.meta().status, SessionStatus::Idle);
    assert_eq!(opened.events().len(), 20);
    let payloads: Vec<&EventPayload> = opened.events().iter().map(|e| &e.payload).collect();
    assert!(
        !payloads
            .iter()
            .any(|payload| matches!(payload, EventPayload::Unknown { .. })),
        "every record a released build wrote is one this build knows"
    );
    assert!(
        payloads.iter().any(
            |payload| matches!(payload, EventPayload::Warning { code, .. } if code == "checkpoints")
        ),
        "`warning` reads as a session warning"
    );
    let cited: Vec<&str> = payloads
        .iter()
        .filter_map(|payload| match payload {
            EventPayload::ModelResponse {
                reply_blob, blocks, ..
            } if !blocks.is_empty() => reply_blob.as_ref().map(BlobRef::as_str),
            _ => None,
        })
        .collect();
    assert_eq!(
        cited,
        replies
            .iter()
            .map(|reply| format!("sha256:{reply}"))
            .collect::<Vec<_>>(),
        "`raw_blob` reads as the reply blob, beside blocks built from the old fields"
    );

    let forked = store.fork(&id, None).expect("fork the golden log");
    let fork_dir = store.dir(&forked.id).expect("fork path");
    let source_lines: Vec<&[u8]> = GOLDEN_V0_10_0.split_inclusive(|b| *b == b'\n').collect();
    let fork_log = fs::read(fork_dir.join(EVENTS_FILE)).expect("fork log");
    let fork_records: Vec<&[u8]> = fork_log.split_inclusive(|b| *b == b'\n').collect();
    assert_eq!(
        &fork_records[1..],
        &source_lines[1..],
        "untouched records stay verbatim"
    );
    for reply in &replies {
        assert!(
            fork_dir.join(BLOBS_DIR).join(reply).is_file(),
            "a blob cited as `raw_blob` is in the fork"
        );
    }
}

/// Every log `scripts/record-golden-log.py` recorded for a release reads with no
/// unknown record, and a fork copies it.
#[test]
fn a_golden_log_recorded_for_a_release_reads_and_forks() {
    for (version, log) in RECORDED_LOGS {
        let (_home, store) = store();
        let (id, dir) = golden_session(&store);
        fs::write(dir.join(EVENTS_FILE), log).expect("a log");

        let opened = store.open(&id).expect("open the golden log");
        assert_eq!(opened.meta().cwd, "/work", "{version}");
        assert_eq!(
            opened.meta().title.as_deref(),
            Some("Golden log"),
            "{version}"
        );
        assert_eq!(opened.meta().status, SessionStatus::Idle, "{version}");
        assert!(
            !opened
                .events()
                .iter()
                .any(|event| matches!(event.payload, EventPayload::Unknown { .. })),
            "{version}: every record a released build wrote is one this build knows"
        );

        let forked = store.fork(&id, None).expect("fork the golden log");
        let fork_dir = store.dir(&forked.id).expect("fork path");
        let source_lines: Vec<&[u8]> = log.split_inclusive(|b| *b == b'\n').collect();
        let fork_log = fs::read(fork_dir.join(EVENTS_FILE)).expect("fork log");
        let fork_records: Vec<&[u8]> = fork_log.split_inclusive(|b| *b == b'\n').collect();
        assert_eq!(opened.events().len(), source_lines.len(), "{version}");
        assert_eq!(
            &fork_records[1..],
            &source_lines[1..],
            "{version}: untouched records stay verbatim"
        );
    }
}

/// A future additive event is unknown to this build: it stays readable,
/// does not break metadata, and a fork copies its exact bytes rather than
/// re-serializing fields this build does not model.
#[test]
fn a_fork_preserves_an_unknown_future_event_verbatim() {
    let (_home, store) = store();
    let (id, dir) = golden_session(&store);
    let unknown = br#"{"seq": 8, "ts": "2026-09-01T10:00:07.000Z", "type": "future.widget", "detail": {"z": 1, "a": [true, null]}, "kept": "yes"}"#;
    append(&dir, unknown);
    append(&dir, b"\n");

    let read = read_log(&dir).expect("read unknown event");
    let EventPayload::Unknown { r#type, raw } = &read.events[7].payload else {
        panic!("expected Unknown, got {:?}", read.events[7].payload);
    };
    assert_eq!(r#type, "future.widget");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(raw.get()).expect("raw payload"),
        serde_json::json!({
            "type": "future.widget",
            "detail": {"z": 1, "a": [true, null]},
            "kept": "yes",
        })
    );

    let opened = store.open(&id).expect("open with unknown event");
    assert_eq!(opened.events().len(), 8);
    assert_eq!(opened.meta().title.as_deref(), Some("Golden log"));
    let forked = store.fork(&id, None).expect("fork with unknown event");
    let fork_log =
        fs::read(store.dir(&forked.id).expect("fork path").join(EVENTS_FILE)).expect("fork log");
    let mut expected_tail = b"\n".to_vec();
    expected_tail.extend_from_slice(unknown);
    expected_tail.push(b'\n');
    assert!(
        fork_log.ends_with(&expected_tail),
        "the unknown line's whitespace, key order, and fields are copied byte-for-byte"
    );
    let fork_events = store.committed(&forked.id).expect("read fork");
    assert!(matches!(
        &fork_events.last().expect("unknown survives").payload,
        EventPayload::Unknown { r#type, .. } if r#type == "future.widget"
    ));
}

/// A schema-v1 record written under the old `warning` tag upgrades on read,
/// and a fork copies the untouched line verbatim so reopening it still works.
#[test]
fn a_v1_warning_record_is_upgraded_on_read() {
    let (_home, store) = store();
    let (id, dir) = golden_session(&store);
    let warning = br#"{"seq":8,"ts":"2026-09-01T10:00:07.000Z","type":"warning","code":"truncated","message":"reply hit the token limit"}"#;
    append(&dir, warning);
    append(&dir, b"\n");

    let events = store.committed(&id).expect("read v1 warning");
    assert_eq!(
        events[7].payload,
        EventPayload::Warning {
            code: "truncated".to_owned(),
            message: "reply hit the token limit".to_owned(),
            hint: None,
        }
    );

    let forked = store.fork(&id, None).expect("fork v1 warning");
    let fork_dir = store.dir(&forked.id).expect("fork path");
    let fork_log = fs::read(fork_dir.join(EVENTS_FILE)).expect("fork log");
    assert!(fork_log.ends_with(&[&warning[..], b"\n"].concat()));
    let header = fork_log
        .split(|byte| *byte == b'\n')
        .next()
        .expect("a header");
    let schema = servo_agent_plugin_sdk::log_schema(header).expect("it parses");
    assert_eq!(
        schema.expect("a header").version,
        EVENT_SCHEMA_VERSION,
        "what closes the copy is written by this build"
    );
    assert!(matches!(
        store.committed(&forked.id).expect("read fork")[7].payload,
        EventPayload::Warning { .. }
    ));
}

/// A complete newer log is refused by every whole-log reader with a clear
/// upgrade error before its unfamiliar fields are called corruption.
#[test]
fn a_newer_schema_log_is_reported_as_newer() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(
            &dir,
            b"{\"seq\":1,\"ts\":\"2026-09-01T10:00:00.000Z\",\"type\":\"session.created\",\"schema_version\":99,\"servo_version\":\"9.9.9\",\"future_field\":true}\n",
        );

    let check = |error: &StoreError| {
        assert!(
            matches!(
                error,
                StoreError::NewerLog {
                    schema_version: 99,
                    written_by: Some(by),
                } if by == "9.9.9"
            ),
            "{error:?}"
        );
        let text = error.to_string();
        assert!(text.contains("newer Servo"), "{text}");
        assert!(text.contains("9.9.9"), "{text}");
        assert!(text.contains("version 19"), "{text}");
    };
    check(&store.committed(&id).expect_err("committed refuses newer"));
    check(&store.open(&id).expect_err("open refuses newer"));
    check(&store.children_of(&id).expect_err("children refuses newer"));
    check(&store.fork(&id, None).expect_err("fork refuses newer"));
    let listed = store.list(None).expect("list");
    assert!(listed.entries.is_empty());
    check(&listed.skipped[0].error);
    assert!(matches!(
        listed.skipped[0].error,
        StoreError::NewerLog { .. }
    ));

    // A valid cached index does not make the newer log listable.
    let (cached_id, cached_dir) = golden_session(&store);
    let cached_meta = store.open(&cached_id).expect("golden open").meta().clone();
    write_meta(&cached_dir, &cached_meta, Sync::Full).expect("seed cached meta");
    fs::write(
            cached_dir.join(EVENTS_FILE),
            b"{\"seq\":1,\"ts\":\"2026-09-01T10:00:00.000Z\",\"type\":\"session.created\",\"schema_version\":99,\"servo_version\":\"9.9.9\"}\n",
        )
        .expect("newer cached log");
    let listed = store.list(None).expect("list with cache");
    assert!(
        listed.entries.is_empty(),
        "cached meta must not hide a newer log"
    );
    check(
        &listed
            .skipped
            .iter()
            .find(|skipped| skipped.id == cached_id)
            .expect("newer skipped")
            .error,
    );
}

/// The first line of a log names the Servo that began it, and one that went on with it since
/// can have written records that this build does not know.
#[test]
fn a_log_that_a_newer_servo_went_on_with_is_reported_as_newer() {
    let (_home, store) = store();
    let (id, dir) = golden_session(&store);
    append(
        &dir,
        b"{\"seq\":900,\"ts\":\"2026-09-01T10:00:00.000Z\",\"type\":\"session.resumed\",\"schema_version\":99,\"servo_version\":\"9.9.9\",\"future_field\":true}\n",
    );
    let before = fs::read(dir.join(EVENTS_FILE)).expect("the log");
    for error in [
        store.open(&id).map(drop).expect_err("open refuses it"),
        store.committed(&id).map(drop).expect_err("so does a read"),
        store.fork(&id, None).map(drop).expect_err("and a fork"),
    ] {
        assert!(
            matches!(
                error,
                StoreError::NewerLog {
                    schema_version: 99,
                    ..
                }
            ),
            "{error:?}"
        );
    }
    assert_eq!(fs::read(dir.join(EVENTS_FILE)).expect("the log"), before);
}

/// A torn newer header has no newline and is not a record any reader
/// recognizes yet. It stays ignored rather than becoming a version error.
#[test]
fn a_torn_newer_header_is_not_a_schema_error() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(
        &dir,
        b"{\"type\":\"session.created\",\"schema_version\":14,\"servo_version\":\"9.9.9\"",
    );
    assert!(store.committed(&id).expect("torn tail ignored").is_empty());
}

/// A version below the oldest supported one is corruption naming the line,
/// while a malformed known record remains ordinary line corruption.
#[test]
fn an_unsupported_old_schema_is_corrupt() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(
        &dir,
        b"{\"type\":\"session.created\",\"schema_version\":0}\n",
    );
    match store.committed(&id).expect_err("unsupported old log") {
        StoreError::Corrupt { reason, .. } => {
            assert!(reason.contains("line 1"), "{reason}");
            assert!(
                reason.contains("unsupported event schema version 0"),
                "{reason}"
            );
        }
        other => panic!("expected Corrupt, got {other:?}"),
    }
}

#[test]
fn a_malformed_known_record_in_an_older_log_stays_corrupt() {
    let (_home, store) = store();
    let (id, dir) = golden_session(&store);
    append(&dir, b"{\"seq\":8,\"type\":\"user.message\"}\n");
    match store.committed(&id).expect_err("malformed known record") {
        StoreError::Corrupt { reason, .. } => {
            assert!(reason.contains("line 8"), "{reason}");
            assert!(reason.contains("msg_id"), "{reason}");
        }
        other => panic!("expected Corrupt, got {other:?}"),
    }
}

#[test]
fn resuming_refuses_to_hide_a_session_it_cannot_read() {
    let (_home, store) = store();
    let (_broken, dir) = leftover(&store);
    append(&dir, b"{\"seq\":1,\"type\":\"user.message\"}\n");

    // Nothing readable is here, and the one candidate is the broken one:
    // say so rather than "nothing to resume".
    match store.latest_in("/work") {
        Err(StoreError::Corrupt { .. }) => {}
        other => panic!("expected Corrupt, got {other:?}"),
    }
}

#[test]
fn a_session_with_no_log_is_not_reported_as_skipped() {
    let (_home, store) = store();
    let (_id, dir) = leftover(&store);

    // No log at all: a directory made before its first event.
    let listed = store.list(None).expect("list");
    assert!(listed.entries.is_empty());
    assert!(listed.skipped.is_empty(), "{:?}", listed.skipped);

    // An empty one is the same session: a crash before the first byte is
    // nothing that started, and not something to warn about either.
    append(&dir, b"");
    let listed = store.list(None).expect("list");
    assert!(listed.entries.is_empty());
    assert!(listed.skipped.is_empty(), "{:?}", listed.skipped);
}

#[cfg(unix)]
#[test]
fn a_session_whose_log_cannot_be_stated_is_reported_rather_than_hidden() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_home, store) = store();

    let readable = Arc::new(store.create(new_session("/work")).expect("create"));
    let readable_id = readable.meta().id.clone();
    let events = readable.sink(Arc::new(DiscardEvents));
    events.write(created(&readable_id, "/work")).expect("write");
    drop(events);
    drop(readable);

    let hidden = Arc::new(store.create(new_session("/work")).expect("create"));
    let hidden_id = hidden.meta().id.clone();
    let hidden_dir = hidden.dir().to_path_buf();
    let hidden_log = hidden_dir.join(EVENTS_FILE);
    let events = hidden.sink(Arc::new(DiscardEvents));
    events.write(created(&hidden_id, "/work")).expect("write");
    drop(events);
    drop(hidden);

    // Without search permission on the directory, the log cannot be stat'ed
    // at all: not missing, not empty, so the session is owed a diagnostic.
    fs::set_permissions(&hidden_dir, fs::Permissions::from_mode(0o000))
        .expect("remove search permission");
    if fs::metadata(&hidden_log).is_ok() {
        // A process that ignores the mode (root) cannot stage this.
        fs::set_permissions(&hidden_dir, fs::Permissions::from_mode(0o700)).expect("restore");
        return;
    }

    let listed = store.list(None).expect("list");
    let latest = store.latest_in("/work");
    // Restore before the temp directory drops: it cannot remove a directory
    // it may not search.
    fs::set_permissions(&hidden_dir, fs::Permissions::from_mode(0o700)).expect("restore");

    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.entries[0].id, readable_id);
    assert_eq!(listed.skipped.len(), 1);
    assert_eq!(listed.skipped[0].id, hidden_id);
    match &listed.skipped[0].error {
        StoreError::Io { path, source } => {
            assert_eq!(path, &hidden_log);
            assert_eq!(source.kind(), io::ErrorKind::PermissionDenied);
        }
        other => panic!("expected an io failure, got {other:?}"),
    }
    // The warning names the session and the file that stopped it.
    let line = listed.skipped[0].to_string();
    assert!(line.contains(hidden_id.as_str()), "{line}");
    assert!(line.contains(&hidden_log.display().to_string()), "{line}");

    // And a resume of the readable one has to say it passed this over.
    let (latest, bypassed) = latest.expect("a resume still has a session");
    assert_eq!(latest, readable_id);
    assert_eq!(bypassed.len(), 1);
    assert_eq!(bypassed[0].id, hidden_id);
}

#[test]
fn a_lost_index_is_rebuilt_from_the_log() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    append(
        &dir,
        &jsonl(&[created(&id, "/work"), user(2, "first line\nsecond")]),
    );
    assert!(!dir.join(META_FILE).exists(), "no index was ever written");

    let reopened = store.open(&id).expect("open");
    let meta = reopened.meta();
    assert_eq!(meta.cwd, "/work");
    assert_eq!(meta.model, "m");
    assert_eq!(meta.title.as_deref(), Some("first line"));
    assert_eq!(meta.created_at, "2026-12-09T10:00:00.000Z");
    assert_eq!(meta.updated_at, "2026-12-09T10:00:01.000Z");
    drop(reopened);

    // Rebuilding writes the index back, so the next read does not have to.
    assert!(dir.join(META_FILE).is_file());
}

#[test]
fn a_title_is_the_first_line_trimmed_and_shortened() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    let long = format!("  {}  \nmore", "x".repeat(80));
    append(&dir, &jsonl(&[created(&id, "/work"), user(2, &long)]));

    let meta = store.open(&id).expect("open").meta();
    let title = meta.title.expect("title");
    assert_eq!(title.chars().count(), TITLE_CHARS);
    assert!(title.starts_with('x'));
    assert!(title.ends_with('…'), "{title}");
}

#[test]
fn listing_puts_recent_activity_first_and_filters_by_directory() {
    let (_home, store) = store();
    let (here_id, dir) = leftover(&store);

    // A second session with a cached entry that claims to be newer than
    // its log, and a first one whose entry only exists in its log: the
    // listing sorts by the logs, not by the cache, and does not stop
    // reading one because an index is there.
    let there = store.create(new_session("/there")).expect("create");
    let there_id = there.meta().id.clone();
    append(there.dir(), &jsonl(&[created(&there_id, "/there")]));
    dated_by_index(&there, "2026-12-09T12:00:00.000Z");
    drop(there);

    append(
        &dir,
        &jsonl(&[created(&here_id, "/here"), user(2, "later")]),
    );
    // The log's timestamp is what a rebuilt index uses.
    assert!(!dir.join(META_FILE).exists());

    let all = store.list(None).expect("list").entries;
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].cwd, "/here");

    let only_here = store.list(Some("/here")).expect("list").entries;
    assert_eq!(only_here.len(), 1);
    assert_eq!(only_here[0].id, here_id);
    assert_eq!(only_here[0].title.as_deref(), Some("later"));
    assert_eq!(store.latest_in("/here").expect("latest").0, here_id);
}

/// What a listing that remembers the last one finds is what one that reads everything finds.
#[test]
fn a_listing_that_remembers_the_last_one_sees_every_change() {
    let (_home, store) = store();
    let index = SessionIndex::default();
    let same = |what: &str| {
        let (again, all) = (store.list_again(&index), store.list(None));
        let (again, all) = (again.expect("list"), all.expect("list"));
        assert_eq!(again.entries, all.entries, "{what}");
        assert_eq!(again.unsaved, all.unsaved, "{what}");
        assert_eq!(again.skipped.len(), all.skipped.len(), "{what}");
        again.entries
    };
    assert!(same("no session").is_empty());

    let (first, first_dir) = leftover(&store);
    append(&first_dir, &jsonl(&[created(&first, "/one")]));
    let (second, second_dir) = leftover(&store);
    append(&second_dir, &jsonl(&[created(&second, "/two")]));
    assert_eq!(same("two sessions").len(), 2);
    assert_eq!(same("nothing changed").len(), 2);

    append(&first_dir, &jsonl(&[user(2, "later")]));
    let listed = same("a message");
    assert_eq!(listed[0].id, first);
    assert_eq!(listed[0].title.as_deref(), Some("later"));

    store.rename(&second, "Named").expect("rename");
    let listed = same("a name");
    assert!(
        listed
            .iter()
            .any(|meta| meta.title.as_deref() == Some("Named"))
    );

    // A cached entry that changes without its log.
    let mut meta = read_meta(&second_dir).expect("meta");
    meta.cwd = "/moved".to_owned();
    write_meta(&second_dir, &meta, Sync::Full).expect("write");
    assert!(same("a new cache").iter().any(|meta| meta.cwd == "/moved"));

    fs::write(first_dir.join(EVENTS_FILE), "not a log\n").expect("write");
    let _ = same("a log that cannot be read");
    fs::remove_dir_all(&second_dir).expect("remove");
    assert!(same("one is gone").iter().all(|meta| meta.id != second));
}

#[test]
fn a_session_that_has_not_changed_is_not_read_again() {
    let (_home, store) = store();
    let index = SessionIndex::default();
    let (id, dir) = leftover(&store);
    append(&dir, &jsonl(&[created(&id, "/one")]));
    store.list_again(&index).expect("list");

    // Only what is remembered can say this, since no file does.
    let mut known = index.0.lock().expect("no listing");
    known.get_mut(&id).expect("it was listed").meta.cwd = "/remembered".to_owned();
    drop(known);
    assert_eq!(
        store.list_again(&index).expect("list").entries[0].cwd,
        "/remembered"
    );

    append(&dir, &jsonl(&[user(2, "more")]));
    assert_eq!(
        store.list_again(&index).expect("list").entries[0].cwd,
        "/one"
    );
}

#[test]
fn a_session_started_through_a_symlink_is_listed_where_its_directory_is() {
    let (_home, store) = store();
    let base = std::env::temp_dir().join(format!("servo-store-symlink-{}", std::process::id()));
    let real = base.join("real");
    std::fs::create_dir_all(&real).expect("a directory");
    let link = base.join("link");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&real, &link).expect("a symlink");
    let spelled = real.display().to_string();

    let session = Arc::new(store.create(new_session(&spelled)).expect("create"));
    let id = session.meta().id.clone();
    let events = session.sink(Arc::new(DiscardEvents));
    events.write(created(&id, &spelled)).expect("write");
    drop(events);
    drop(session);

    // The session recorded the directory it was started in; a caller in the
    // same directory through the other name is asking about the same place.
    let asked = link.display().to_string();
    let listed = store.list(Some(&asked)).expect("list").entries;
    assert_eq!(listed.len(), 1, "the listing found the session");
    assert_eq!(listed[0].id, id);
    assert_eq!(store.latest_in(&asked).expect("latest").0, id);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_resume_dates_a_session_by_its_log_not_by_a_stale_index() {
    let (_home, store) = store();

    // The session that was used last, and the index write that would have
    // said so never landed: its cache still names an hour earlier.
    let used_last = Arc::new(store.create(new_session("/work")).expect("create"));
    let used_last_id = used_last.meta().id.clone();
    let used_last_dir = used_last.dir().to_path_buf();
    let events = used_last.sink(Arc::new(DiscardEvents));
    events
        .write(created(&used_last_id, "/work"))
        .expect("write");
    events
        .write(user(2, "the one that moved on"))
        .expect("write");
    drop(events);
    dated_by_index(&used_last, "2026-12-09T09:00:00.000Z");
    drop(used_last);

    // A session the cache says is newer, whose log stops an event earlier.
    let listed_first = Arc::new(store.create(new_session("/work")).expect("create"));
    let listed_first_id = listed_first.meta().id.clone();
    let events = listed_first.sink(Arc::new(DiscardEvents));
    events
        .write(created(&listed_first_id, "/work"))
        .expect("write");
    drop(events);
    drop(listed_first);

    // A listing and a resume both read the log, so the stale cache cannot
    // put the wrong session first.
    let listed = store.list(Some("/work")).expect("list");
    assert_eq!(listed.entries[0].id, used_last_id);
    let (latest, skipped) = store.latest_in("/work").expect("latest");
    assert_eq!(latest, used_last_id);
    assert!(skipped.is_empty());
    // Reading wrote nothing: the stale entry is still there for the next
    // scan to repair, with its lock, instead of being rewritten here.
    assert_eq!(
        read_meta(&used_last_dir).expect("index").updated_at,
        "2026-12-09T09:00:00.000Z"
    );
}

#[cfg(unix)]
#[test]
fn a_session_whose_log_cannot_be_read_still_lets_a_resume_choose() {
    let (_home, store) = store();

    let readable = Arc::new(store.create(new_session("/work")).expect("create"));
    let readable_id = readable.meta().id.clone();
    let events = readable.sink(Arc::new(DiscardEvents));
    events.write(created(&readable_id, "/work")).expect("write");
    drop(events);
    drop(readable);

    // Something that is not a log where the log should be: opening it fails
    // for every process, so this session's time has to come from its index.
    let unreadable = store.create(new_session("/work")).expect("create");
    let unreadable_id = unreadable.meta().id.clone();
    let dir = unreadable.dir().to_path_buf();
    dated_by_index(&unreadable, "2026-12-09T11:00:00.000Z");
    // Planted while the handle is open, because a handle that closes on a
    // directory with no committed event takes the directory with it.
    fs::create_dir(dir.join(EVENTS_FILE)).expect("a directory in the log's place");
    drop(unreadable);
    assert!(has_committed_event(&dir).expect("stat the log"));

    let (latest, skipped) = store.latest_in("/work").expect("latest");
    assert_eq!(latest, unreadable_id);
    assert!(skipped.is_empty(), "{skipped:?}");
}

/// A session started in `cwd` whose log ends at `last`: a child of the
/// session and depth in `parent` when one is named.
fn stored_until(
    store: &SessionStore,
    cwd: &str,
    parent: Option<(&SessionId, u8)>,
    last: &str,
) -> SessionId {
    let open = match parent {
        Some((parent, depth)) => store.create_child(parent, depth, new_session(cwd)),
        None => store.create(new_session(cwd)),
    };
    let open = Arc::new(open.expect("create"));
    let id = open.meta().id.clone();
    let events = open.sink(Arc::new(DiscardEvents));
    let (parent_id, depth) = parent.map_or((None, 0), |(parent, depth)| (Some(parent), depth));
    events
        .write(spawned(&id, cwd, parent_id, depth))
        .expect("write");
    events.write(user_at(2, last, "the work")).expect("write");
    id
}

/// The crash this guards: servo dies inside `delegate`, so the child holds
/// the newest log in the directory while the parent is the conversation a
/// person left unfinished. Resuming the child would never settle the parent.
#[test]
fn a_resume_takes_the_newest_session_a_person_started_not_a_newer_child() {
    let (_home, store) = store();
    let parent = stored_until(&store, "/work", None, "2026-12-09T10:30:00.000Z");
    let child = stored_until(
        &store,
        "/work",
        Some((&parent, 1)),
        "2026-12-09T11:00:00.000Z",
    );

    let (latest, skipped) = store.latest_in("/work").expect("latest");
    assert_eq!(
        latest, parent,
        "the child is not a conversation a person began"
    );
    assert!(skipped.is_empty(), "{skipped:?}");

    // A listing is where a child is still found: it is listed, newest first,
    // and a resume by its id still names it.
    let listed: Vec<SessionId> = store
        .list(Some("/work"))
        .expect("list")
        .entries
        .into_iter()
        .map(|meta| meta.id)
        .collect();
    assert_eq!(listed, vec![child.clone(), parent]);
    assert_eq!(store.resolve(child.as_str()).expect("by id"), child);
}

#[test]
fn a_grandchild_is_passed_over_as_a_child_is() {
    let (_home, store) = store();
    let parent = stored_until(&store, "/work", None, "2026-12-09T10:30:00.000Z");
    let child = stored_until(
        &store,
        "/work",
        Some((&parent, 1)),
        "2026-12-09T11:00:00.000Z",
    );
    stored_until(
        &store,
        "/work",
        Some((&child, 2)),
        "2026-12-09T12:00:00.000Z",
    );

    assert_eq!(store.latest_in("/work").expect("latest").0, parent);
}

#[test]
fn a_session_in_another_directory_does_not_decide_the_latest_here() {
    let (_home, store) = store();
    let here = stored_until(&store, "/work", None, "2026-12-09T10:30:00.000Z");
    stored_until(
        &store,
        "/work",
        Some((&here, 1)),
        "2026-12-09T11:00:00.000Z",
    );
    let there = stored_until(&store, "/other", None, "2026-12-09T12:00:00.000Z");

    assert_eq!(store.latest_in("/work").expect("latest").0, here);
    assert_eq!(store.latest_in("/other").expect("latest").0, there);
}

/// A directory whose log cannot be read has no parentage to read, so it may
/// be the one a person started: it stays a candidate, and with nothing else
/// to resume its error is the answer instead of a claim that only children
/// are stored.
#[test]
fn an_unreadable_session_is_still_a_candidate_beside_children() {
    let (_home, store) = store();
    let parent = crate::id::new_session_id();
    stored_until(
        &store,
        "/work",
        Some((&parent, 1)),
        "2026-12-09T11:00:00.000Z",
    );
    let (_broken, dir) = leftover(&store);
    append(&dir, b"{\"seq\":1,\"type\":\"user.message\"}\n");

    match store.latest_in("/work") {
        Err(StoreError::Corrupt { .. }) => {}
        other => panic!("expected Corrupt, got {other:?}"),
    }
}

/// Children are skipped, so a directory that holds nothing else has nothing
/// to resume; saying "no stored session" would be false, because `session ls`
/// lists them, and a person told so would have nowhere to go.
#[test]
fn a_directory_holding_only_children_has_nothing_to_resume_and_says_why() {
    let (_home, store) = store();
    let parent = crate::id::new_session_id();
    stored_until(
        &store,
        "/work",
        Some((&parent, 1)),
        "2026-12-09T11:00:00.000Z",
    );

    let error = store
        .latest_in("/work")
        .expect_err("a child is not what latest resumes");
    assert!(
        matches!(error, StoreError::NothingToResume { .. }),
        "{error:?}"
    );
    let said = error.to_string();
    assert!(said.contains("/work"), "{said}");
    assert!(
        said.contains("child"),
        "it says what was passed over: {said}"
    );
}

/// A folder under `base` that a session can be started in, with a `.git` of its own
/// when `checkout` says it is the root of one.
fn folder(base: &Path, path: &str, checkout: bool) -> String {
    let folder = base.join(path);
    let made = if checkout {
        folder.join(".git")
    } else {
        folder.clone()
    };
    fs::create_dir_all(made).expect("a folder");
    folder.to_str().expect("utf8").to_owned()
}

/// Where in a checkout a session was started does not hide it from a person who is
/// somewhere else in it, and a checkout of its own keeps its own sessions.
#[test]
fn here_is_the_whole_checkout_and_no_other() {
    let (_home, store) = store();
    let work = tempfile::tempdir().expect("temp dir");
    let base = work.path().canonicalize().expect("canonical");
    let root = folder(&base, "repo", true);
    let api = folder(&base, "repo/api/src", false);
    let docs = folder(&base, "repo/docs", false);
    let cloned = folder(&base, "repo/vendor/lib", true);
    let worktree = folder(&base, "repo/worktrees/fix", true);
    let mut started = BTreeMap::new();
    for (hour, cwd) in [&root, &api, &cloned, &worktree].into_iter().enumerate() {
        let at = format!("2026-12-09T1{hour}:00:00.000Z");
        started.insert(cwd.clone(), stored_until(&store, cwd, None, &at));
    }
    let here = |cwd: &str| -> Vec<SessionId> {
        let listed = store.list_here(cwd).expect("list").entries;
        listed.into_iter().map(|meta| meta.id).collect()
    };

    for cwd in [&root, &api, &docs] {
        assert_eq!(
            here(cwd),
            [started[&api].clone(), started[&root].clone()],
            "{cwd}"
        );
        assert_eq!(
            store.latest_in(cwd).expect("latest").0,
            started[&api],
            "{cwd}"
        );
    }
    assert_eq!(here(&cloned), [started[&cloned].clone()]);
    assert_eq!(here(&worktree), [started[&worktree].clone()]);
    // Git has not registered the one that looks like a worktree.
    let listed = store.list_repository(&root).expect("list").entries;
    let listed: Vec<_> = listed.into_iter().map(|meta| meta.id).collect();
    assert_eq!(listed, here(&root));
    // The exact folder is still what a filter by folder asks for.
    let exact = store.list(Some(&docs)).expect("list").entries;
    assert!(exact.is_empty(), "{exact:?}");
}

#[test]
fn a_repository_has_the_sessions_of_all_its_worktrees() {
    let (_home, store) = store();
    let work = tempfile::tempdir().expect("temp dir");
    let base = work.path().canonicalize().expect("canonical");
    let root = folder(&base, "repo", true);
    let cloned = folder(&base, "repo/vendor/lib", true);
    let tree = folder(&base, "fix", false);
    let below = folder(&base, "fix/src", false);
    let admin = Path::new(&root).join(".git/worktrees/fix");
    fs::create_dir_all(&admin).expect("registered");
    fs::write(admin.join("commondir"), "../..\n").expect("written");
    fs::write(admin.join("gitdir"), format!("{tree}/.git\n")).expect("written");
    let pointer = format!("gitdir: {}\n", admin.display());
    fs::write(Path::new(&tree).join(".git"), pointer).expect("written");
    let at = |hour: u8| format!("2026-12-09T1{hour}:00:00.000Z");
    let main = stored_until(&store, &root, None, &at(0));
    let linked = stored_until(&store, &below, None, &at(1));
    stored_until(&store, &cloned, None, &at(2));

    for cwd in [&root, &tree, &below] {
        let listed = store.list_repository(cwd).expect("list").entries;
        let listed: Vec<_> = listed.into_iter().map(|meta| meta.id).collect();
        assert_eq!(listed, [linked.clone(), main.clone()], "{cwd}");
    }
    assert_eq!(store.latest_in(&root).expect("latest").0, main);
}

/// Without a checkout there is nothing to say two folders belong together.
#[test]
fn outside_a_repository_here_is_the_folder_itself() {
    let (_home, store) = store();
    let work = tempfile::tempdir().expect("temp dir");
    let base = work.path().canonicalize().expect("canonical");
    let notes = folder(&base, "notes", false);
    let inner = folder(&base, "notes/today", false);
    let id = stored_until(&store, &notes, None, "2026-12-09T10:00:00.000Z");

    assert_eq!(store.latest_in(&notes).expect("latest").0, id);
    let listed = |cwd: &str| store.list_repository(cwd).expect("list").entries.len();
    assert_eq!((listed(&notes), listed(&inner)), (1, 0));
    assert!(matches!(
        store.latest_in(&inner),
        Err(StoreError::NothingToResume { cwd, .. }) if cwd == inner
    ));
}

/// A session whose folder is gone could have been in any checkout, so none claims
/// it, and the refusal names the checkout that was searched.
#[test]
fn a_session_whose_folder_is_gone_is_in_no_checkout() {
    let (_home, store) = store();
    let work = tempfile::tempdir().expect("temp dir");
    let base = work.path().canonicalize().expect("canonical");
    let root = folder(&base, "repo", true);
    let sub = folder(&base, "repo/sub", false);
    let gone = format!("{root}/gone");
    stored_until(&store, &gone, None, "2026-12-09T10:00:00.000Z");

    assert!(store.list_here(&root).expect("list").entries.is_empty());
    assert_eq!(store.list(None).expect("list").entries.len(), 1);
    assert!(matches!(
        store.latest_in(&sub),
        Err(StoreError::NothingToResume { cwd, .. }) if cwd == root
    ));
}

#[test]
fn a_directory_that_was_never_used_has_no_session_to_resume() {
    let (_home, store) = store();
    match store.latest_in("/nowhere") {
        Err(StoreError::NothingToResume { cwd, only_children }) => {
            assert_eq!(cwd, "/nowhere");
            assert!(!only_children, "nothing is stored, so nothing was skipped");
        }
        other => panic!("expected NothingToResume, got {other:?}"),
    }
}

#[test]
fn a_developer_message_updates_time_without_deriving_the_title() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    let developer = Event::committed(
        2,
        "2026-12-09T10:00:01.000Z",
        CommittedPayload::DeveloperMessage {
            prompt_changes: Vec::new(),
            msg_id: MsgId::from("msg_1"),
            content: "a background job settled".to_owned(),
            trigger: Some(servo_agent_plugin_sdk::WakeTrigger::BackgroundJobs { count: 1 }),
            steered: false,
            quiet: false,
        },
    );
    events.write(developer).expect("write");
    let meta = open.meta();
    assert_eq!(meta.title, None);
    assert_eq!(meta.updated_at, "2026-12-09T10:00:01.000Z");
}

#[test]
fn the_log_is_what_the_sink_writes() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    events.write(user(2, "hello")).expect("write");

    // The index follows the log as it is written, without reopening: the
    // created event publishes it, and the message adds a title.
    let meta = open.meta();
    assert_eq!(meta.title.as_deref(), Some("hello"));
    assert_eq!(meta.updated_at, "2026-12-09T10:00:01.000Z");
    assert!(open.dir().join(META_FILE).is_file());

    drop(events);
    drop(open);
    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.events().len(), 2);
    assert_eq!(reopened.meta().title.as_deref(), Some("hello"));
}

/// A title is drawn by every listing, so it is folded like any other text a
/// surface reads: the log keeps what was recorded and the index does not.
#[test]
fn a_title_is_folded_without_bidi_controls_from_either_source() {
    let id = named("titled");
    let message = user(2, "fix \u{202e}the \u{2066}parser");
    let (meta, _) = rebuild_meta(&id, std::slice::from_ref(&message));
    assert_eq!(meta.title.as_deref(), Some("fix the parser"));

    for generated in [false, true] {
        let renamed = Event::committed(
            3,
            "2026-12-09T10:00:02.000Z",
            CommittedPayload::SessionRenamed {
                title: "a \u{202e}name\u{2069}".to_owned(),
                generated,
            },
        );
        let (meta, _) = rebuild_meta(&id, &[message.clone(), renamed]);
        assert_eq!(meta.title.as_deref(), Some("a name"), "{generated}");
    }
}

fn from_elsewhere(seq: u64, from: &str, words: &str) -> Event {
    let part = |text: &str| ContentPart::Text {
        text: text.to_owned(),
    };
    Event::committed(
        seq,
        "2026-12-09T10:00:01.000Z",
        CommittedPayload::OutsideMessage {
            msg_id: MsgId::from("msg_1"),
            content: vec![part("Not the owner's.\n"), part(words), part("\n[ends]")],
            from: from.to_owned(),
            steered: false,
            queue_id: None,
        },
    )
}

/// Every listing draws it, so it says that these are not the owner's words.
#[test]
fn a_session_that_began_with_text_from_elsewhere_is_called_by_where_it_came_from() {
    let id = named("titled");
    let first = from_elsewhere(2, "acme/app#7", "it \u{202e}crashes\nat the start");
    let (meta, _) = rebuild_meta(&id, std::slice::from_ref(&first));
    assert_eq!(meta.title.as_deref(), Some("from acme/app#7: it crashes"));
    let (meta, _) = rebuild_meta(&id, &[first, user(3, "fix that")]);
    assert_eq!(meta.title.as_deref(), Some("from acme/app#7: it crashes"));

    let (meta, _) = rebuild_meta(&id, &[from_elsewhere(2, "mail\u{1b}[2J", " \n")]);
    assert_eq!(meta.title.as_deref(), Some("from mail"), "it says nothing");
    let long = "x".repeat(200);
    let (meta, _) = rebuild_meta(&id, &[from_elsewhere(2, "mail", &long)]);
    let title = meta.title.expect("a title");
    assert_eq!(title.chars().count(), TITLE_CHARS);
    assert!(title.starts_with("from mail: xxx"), "{title}");
}

#[test]
fn text_from_elsewhere_does_not_rename_a_session_that_has_a_title() {
    let id = named("titled");
    let events = [
        user(2, "fix the parser"),
        from_elsewhere(3, "mail", "hello"),
    ];
    let (meta, _) = rebuild_meta(&id, &events);
    assert_eq!(meta.title.as_deref(), Some("fix the parser"));
}

#[test]
fn a_first_line_of_only_bidi_controls_is_not_the_title() {
    let message = user(2, "\u{202e}\u{2069}\nthe real line");
    let (meta, _) = rebuild_meta(&named("titled"), &[message]);
    assert_eq!(meta.title.as_deref(), Some("the real line"));
}

#[test]
fn an_index_holding_a_bidi_title_is_listed_without_it() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let dir = open.dir().to_path_buf();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    drop(events);
    drop(open);

    // An index an earlier build wrote, which a listing reads without the log.
    let mut stale = read_meta(&dir).expect("read index");
    stale.title = Some("old\u{202e} name".to_owned());
    write_meta(&dir, &stale, Sync::Full).expect("write stale index");

    let listed = store.list(None).expect("a listing");
    assert_eq!(listed.entries[0].title.as_deref(), Some("old name"));
}

#[test]
fn open_replaces_a_stale_index_with_what_the_log_says() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let dir = open.dir().to_path_buf();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    drop(events);
    drop(open);

    // What a crash, an ignored cache write, or a half-finished resume can
    // leave behind: a valid index naming the wrong model and title.
    let mut stale = read_meta(&dir).expect("read index");
    stale.model = "wrong-model".to_owned();
    stale.provider = "wrong-provider".to_owned();
    stale.title = Some("wrong title".to_owned());
    stale.status = SessionStatus::Active;
    write_meta(&dir, &stale, Sync::Full).expect("write stale index");

    let reopened = store.open(&id).expect("open");
    let meta = reopened.meta();
    assert_eq!(meta.model, "m");
    assert_eq!(meta.provider, "p");
    assert_eq!(meta.title, None);
    assert_eq!(meta.status, SessionStatus::Idle);
    drop(reopened);

    // The repaired entry is on disk, so the next listing reads the truth.
    assert_eq!(read_meta(&dir).expect("read index"), meta);
}

#[test]
fn a_rebuilt_cache_keeps_an_unfinished_turn_active() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let dir = open.dir().to_path_buf();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    events
        .write(Event::committed(
            2,
            "2026-12-09T10:00:01.000Z",
            CommittedPayload::TurnStarted {
                turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
            },
        ))
        .expect("write");
    // What the incremental path decided about this log.
    let incremental = open.meta().status;
    assert_eq!(incremental, SessionStatus::Active);
    drop(events);
    drop(open);

    // The cache a crash lost, rebuilt from the same log: the turn the
    // process died in is still in flight, not a session sitting idle.
    fs::remove_file(dir.join(META_FILE)).expect("drop the cache");
    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.meta().status, SessionStatus::Active);
    assert_eq!(reopened.meta().status, incremental);
    drop(reopened);

    // A listing rebuilds it the same way.
    fs::remove_file(dir.join(META_FILE)).expect("drop the cache");
    let listed = store.list(None).expect("list");
    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.entries[0].status, SessionStatus::Active);
}

#[test]
fn a_child_keeps_its_parent_in_the_index_after_a_rebuild() {
    let (_home, store) = store();
    let parent = Arc::new(store.create(new_session("/work")).expect("create"));
    let parent_id = parent.meta().id.clone();
    let open = Arc::new(
        store
            .create_child(&parent_id, 1, new_session("/work/child"))
            .expect("create"),
    );
    let id = open.meta().id.clone();
    assert_eq!(open.meta().parent_id, Some(parent_id.clone()));
    assert_eq!(open.meta().depth, 1);

    // `session.created` says the same thing, so the index and the log agree.
    let events = open.sink(Arc::new(DiscardEvents));
    events
        .write(spawned(&id, "/work/child", Some(&parent_id), 1))
        .expect("write");
    drop(events);
    drop(open);
    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.meta().parent_id, Some(parent_id.clone()));
    assert_eq!(reopened.meta().depth, 1);
    drop(reopened);

    // A crashed index is rebuilt from the log alone, and the log has it.
    fs::remove_file(store.dir(&id).expect("dir").join(META_FILE)).expect("drop the cache");
    let rebuilt = store.open(&id).expect("open");
    assert_eq!(rebuilt.meta().parent_id, Some(parent_id));
    assert_eq!(rebuilt.meta().depth, 1);
}

#[test]
fn a_resume_override_reaches_the_index() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    events
        .write(Event::committed(
            2,
            "2026-12-09T10:00:01.000Z",
            CommittedPayload::SessionResumed {
                system_prompt_layout: None,
                schema_version: servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION,
                recovered_events: 1,
                dropped_bytes: 0,
                servo_version: "0.1.0".to_owned(),
                system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("abc"),
                system_prompt_blob: BlobRef::new("sha256:abc"),
                model: Some("b/model".to_owned()),
                provider: Some("b".to_owned()),
                reasoning_effort: None,
                executor: None,
            },
        ))
        .expect("write");

    // `-m b/model` on a resume has to stick, or the next flag-free resume
    // reads the model the log says was replaced.
    let meta = open.meta();
    assert_eq!(meta.model, "b/model");
    assert_eq!(meta.provider, "b");
    assert_eq!(meta.servo_version, "0.1.0");
    drop(events);
    drop(open);

    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.meta().model, "b/model");
    assert_eq!(reopened.meta().provider, "b");
    assert_eq!(reopened.meta().servo_version, "0.1.0");
}

#[test]
fn a_complete_unparsable_record_is_corruption_not_a_torn_tail() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);

    // A complete line no reader understands, with valid history after it.
    let before = jsonl(&[created(&id, "/work")]);
    let corrupt = b"{\"seq\":2,\"type\":\"user.message\"}\n";
    let after = jsonl(&[user(3, "hello")]);
    let mut log = before.clone();
    log.extend_from_slice(corrupt);
    log.extend_from_slice(&after);
    append(&dir, &log);

    match store.open(&id) {
        Err(StoreError::Corrupt { path, .. }) => {
            assert_eq!(path, dir.join(EVENTS_FILE));
        }
        other => panic!("expected Corrupt, got {other:?}"),
    }
    // Nothing was truncated: the events behind the bad line are still there.
    assert_eq!(fs::read(dir.join(EVENTS_FILE)).expect("read log"), log);
    // A listing does not delete it either, and it names the one session it
    // could not read instead of failing outright.
    let listed = store.list(None).expect("list");
    assert!(listed.entries.is_empty());
    assert_eq!(listed.skipped.len(), 1);
    assert!(
        matches!(listed.skipped[0].error, StoreError::Corrupt { .. }),
        "{:?}",
        listed.skipped[0]
    );
    assert_eq!(fs::read(dir.join(EVENTS_FILE)).expect("read log"), log);
}

#[test]
fn a_session_is_locked_and_described_before_its_log_is_read() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let dir = open.dir().to_path_buf();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    drop(events);
    drop(open);

    // A complete line no reader understands, which `open` refuses outright.
    append(&dir, b"{\"seq\":2,\"type\":\"user.message\"}\n");
    assert!(matches!(store.open(&id), Err(StoreError::Corrupt { .. })));

    // The lock and the index still come back, so the caller has a directory
    // to reconcile `run/` in before it has to report the unreadable log.
    let locked = store.lock_only(&id).expect("the lock needs neither");
    assert_eq!(locked.dir(), dir.as_path());
    let meta = locked.meta().expect("an index is enough to describe it");
    assert_eq!(meta.cwd, "/work");

    // And the read is where the corruption surfaces, after that work is done.
    assert!(matches!(
        locked.into_session(),
        Err(StoreError::Corrupt { .. })
    ));
}

#[test]
fn the_outcomes_a_resume_reached_stay_until_they_are_recorded() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    assert!(open.pending_reaped().expect("no outcomes").is_empty());

    let reaped = vec![
        (Reaped::Stopped { pid: 4242 }, Some("99-0.guard".to_owned())),
        (
            Reaped::Unverified {
                pid: 4243,
                reason: "ps could not be read".to_owned(),
            },
            Some("99-1.guard".to_owned()),
        ),
        (Reaped::Gone, None),
    ];
    open.remember_reaped(&reaped).expect("remember");
    // Reading is not what clears them, and a second process reads the same
    // list: the records the executor settled are gone from `run/` for good.
    assert_eq!(open.pending_reaped().expect("the outcomes"), reaped);
    assert_eq!(open.pending_reaped().expect("the outcomes"), reaped);

    open.forget_reaped();
    assert!(open.pending_reaped().expect("no outcomes").is_empty());
}

/// A sidecar this build writes keeps the record beside the verdict, and a
/// sidecar an earlier build wrote — a bare verdict with no record — still
/// parses: it lives between a kill and the resume that applies it, so one
/// left by an older binary must not fail the resume.
#[test]
fn an_outcome_file_from_before_records_were_named_still_reads() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let path = open.dir().join(REAPED_FILE);
    fs::write(
            &path,
            br#"[{"stopped":{"pid":4242}}, "gone", {"unverified":{"pid":4243,"reason":"ps could not be read"}}]"#,
        )
        .expect("write the older shape");

    assert_eq!(
        open.pending_reaped().expect("the old outcomes"),
        [
            (Reaped::Stopped { pid: 4242 }, None),
            (Reaped::Gone, None),
            (
                Reaped::Unverified {
                    pid: 4243,
                    reason: "ps could not be read".to_owned(),
                },
                None,
            ),
        ]
    );
}

/// The name is written only when there is one, so a verdict whose record this
/// build could not name reads back exactly as an older file does.
#[test]
fn a_stored_outcome_keeps_the_record_that_settled_it() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let reaped = vec![
        (Reaped::Stopped { pid: 4242 }, Some("99-0.guard".to_owned())),
        (Reaped::Gone, None),
    ];
    open.remember_reaped(&reaped).expect("remember");
    assert_eq!(open.pending_reaped().expect("the outcomes"), reaped);

    let stored: serde_json::Value =
        serde_json::from_slice(&fs::read(open.dir().join(REAPED_FILE)).expect("the sidecar"))
            .expect("the sidecar is json");
    assert_eq!(stored[0]["record"], "99-0.guard");
    assert!(
        stored[1].get("record").is_none(),
        "an unknown record is left out rather than written as null: {stored}"
    );
}

#[test]
fn an_outcome_file_a_crash_tore_is_reported_rather_than_read_as_nothing() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let path = open.dir().join(REAPED_FILE);
    fs::write(&path, b"[{\"stopped\":").expect("write");

    // The file may hold a verdict about a group that is still running. Reading
    // it as nothing would let the caller overwrite what it cannot interpret,
    // so the failure is what comes back and the file is left alone.
    match open.pending_reaped() {
        Err(StoreError::Corrupt { path: reported, .. }) => assert_eq!(reported, path),
        other => panic!("expected Corrupt, got {other:?}"),
    }
    assert_eq!(fs::read(&path).expect("read"), b"[{\"stopped\":");
}

#[test]
fn an_outcome_file_that_cannot_be_read_at_all_is_also_reported() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let path = open.dir().join(REAPED_FILE);
    // A directory where the file should be: the read fails for a reason other
    // than absence, which is not the same thing as no outcomes.
    fs::create_dir(&path).expect("a directory in the file's place");

    match open.pending_reaped() {
        Err(StoreError::Io { path: reported, .. }) => assert_eq!(reported, path),
        other => panic!("expected an io failure, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn the_outcome_file_is_private_and_written_in_one_step() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    open.remember_reaped(&[(Reaped::Stopped { pid: 1 }, None)])
        .expect("remember");

    let path = open.dir().join(REAPED_FILE);
    let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "outcome file");
    assert!(
        !open.dir().join(format!("{REAPED_FILE}.tmp")).exists(),
        "the temporary file is renamed, not left behind"
    );
}

#[cfg(unix)]
#[test]
fn a_fresh_session_is_private_to_its_owner() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let dir = open.dir().to_path_buf();
    let blob = open.write_blob(b"the prompt").expect("write blob");
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    drop(events);
    drop(open);

    let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700, "session directory");
    assert_eq!(mode(&dir.join(BLOBS_DIR)), 0o700, "blobs");
    assert_eq!(mode(&dir.join(OUTPUTS_DIR)), 0o700, "outputs");
    assert_eq!(mode(&dir.join(RUN_DIR)), 0o700, "run");
    assert_eq!(mode(&dir.join(META_FILE)), 0o600, "index");
    assert_eq!(mode(&dir.join(EVENTS_FILE)), 0o600, "log");
    assert_eq!(mode(&dir.join(LOCK_FILE)), 0o600, "lock");
    assert_eq!(
        mode(
            &dir.join(BLOBS_DIR)
                .join(blob.as_str().trim_start_matches("sha256:"))
        ),
        0o600,
        "blob"
    );
}

#[test]
fn a_transient_event_stays_out_of_the_log() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let events = open.sink(Arc::new(DiscardEvents));
    events
        .write(Event::transient(TransientPayload::ModelDelta {
            req_id: servo_agent_plugin_sdk::ReqId::from("req_1"),
            block: None,
            reasoning: None,
            text: Some("hi".to_owned()),
            tool_call_delta: None,
            opaque: None,
        }))
        .expect("write");

    let log = fs::read_to_string(open.dir().join(EVENTS_FILE)).unwrap_or_default();
    assert!(log.is_empty(), "{log}");
}

#[test]
fn writing_the_same_blob_twice_keeps_one_copy() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let first = open.write_blob(b"the prompt").expect("write");
    let second = open.write_blob(b"the prompt").expect("write");

    assert_eq!(first, second);
    assert_eq!(open.read_blob(&first).expect("read"), b"the prompt");
    let count = fs::read_dir(open.dir().join(BLOBS_DIR))
        .expect("read blobs")
        .count();
    assert_eq!(count, 1);
}

#[test]
fn concurrent_writes_of_one_blob_leave_one_complete_copy() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let payload = vec![b'x'; 256 * 1024];
    let barrier = std::sync::Barrier::new(8);
    let refs = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let open = Arc::clone(&open);
                let payload = &payload;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    open.write_blob(payload).expect("write blob")
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("writer"))
            .collect::<Vec<_>>()
    });
    assert!(refs.windows(2).all(|pair| pair[0] == pair[1]));
    assert_eq!(open.read_blob(&refs[0]).expect("read"), payload);
    let names: Vec<_> = fs::read_dir(open.dir().join(BLOBS_DIR))
        .expect("read blobs")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    let name = names[0].to_string_lossy();
    assert!(!name.contains(".tmp"), "{names:?}");
}

#[test]
fn a_zero_length_or_corrupt_blob_is_written_again() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let payload = b"the prompt";
    let hash = sha256_hex(payload);
    let path = open.dir().join(BLOBS_DIR).join(hash.as_str());
    fs::write(&path, b"").expect("seed empty blob");
    open.write_blob(payload).expect("heal empty blob");
    assert_eq!(fs::read(&path).expect("read"), payload);

    fs::write(&path, b"tampered").expect("corrupt blob");
    open.write_blob(payload).expect("heal corrupt blob");
    assert_eq!(fs::read(&path).expect("read"), payload);
    assert_eq!(
        read_private(&path).expect("read private"),
        payload,
        "the healed blob is a regular file"
    );
}

#[test]
fn a_failed_blob_install_keeps_no_temporary_file() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let payload = b"the prompt";
    let hash = sha256_hex(payload);
    let blobs = open.dir().join(BLOBS_DIR);
    let path = blobs.join(hash.as_str());
    fs::create_dir(&path).expect("block the blob path with a directory");
    assert!(open.write_blob(payload).is_err());

    let names: Vec<_> = fs::read_dir(&blobs)
        .expect("read blobs")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(names, vec![hash.as_str().to_owned()], "{names:?}");

    fs::remove_dir(&path).expect("unblock the blob path");
    open.write_blob(payload)
        .expect("write after failed install");
    assert_eq!(
        open.read_blob(&BlobRef::new(format!("sha256:{hash}")))
            .expect("read"),
        payload
    );
}

#[cfg(unix)]
#[test]
fn writing_a_blob_replaces_a_symlink_instead_of_following_it() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let payload = b"the prompt";
    let hash = sha256_hex(payload);
    let path = open.dir().join(BLOBS_DIR).join(hash.as_str());
    let outside = _home.path().join("outside");
    fs::write(&outside, b"keep").expect("seed outside file");
    std::os::unix::fs::symlink(&outside, &path).expect("symlink blob");

    open.write_blob(payload).expect("write blob");
    assert_eq!(fs::read(&outside).expect("outside intact"), b"keep");
    assert_eq!(fs::read(&path).expect("blob is a file"), payload);
    let meta = fs::symlink_metadata(&path).expect("metadata");
    assert!(meta.file_type().is_file(), "not a symlink");
}

#[test]
fn oversized_private_files_are_refused_without_reading_them() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let path = open.dir().join(META_FILE);
    let file = File::create(&path).expect("create oversized index");
    file.set_len(MAX_PRIVATE_FILE_BYTES + 1)
        .expect("sparse file");
    let error = read_private(&path).expect_err("refuse oversized file");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

#[cfg(unix)]
#[test]
fn a_fifo_in_a_session_file_is_refused_without_waiting() {
    use std::time::{Duration, Instant};

    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write created");
    drop(events);
    drop(open);

    let path = store.root().join(id.as_str()).join(META_FILE);
    fs::remove_file(&path).expect("remove index");
    nix::unistd::mkfifo(&path, nix::sys::stat::Mode::from_bits_truncate(0o600))
        .expect("fifo in place of index");
    let started = Instant::now();
    let listed = store.list(None).expect("list");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "listing did not wait"
    );
    assert_eq!(listed.entries.len(), 1, "the log still lists the session");
    let error = read_private(&path).expect_err("refuse fifo");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn making_a_session_directory_refuses_one_already_there() {
    let (_home, store) = store();
    let id = crate::id::new_session_id();
    let dir = store.dir(&id).expect("session path");
    fs::create_dir_all(&dir).expect("existing directory");
    let error = store
        .make_dirs(&dir)
        .expect_err("do not adopt existing directory");
    match error {
        StoreError::Io { source, .. } => {
            assert_eq!(source.kind(), io::ErrorKind::AlreadyExists);
        }
        other => panic!("expected an AlreadyExists io error, got {other:?}"),
    }
    assert!(
        !dir.join(BLOBS_DIR).exists(),
        "nothing was created inside it"
    );
}

/// A blob reference is a content address or it names nothing. A path-shaped
/// one out of a hand-edited record must not reach the filesystem at all:
/// `fs::read` on `/dev/zero` or a FIFO never returns, and on a large file it
/// copies the whole thing into memory before any hash could reject it.
#[test]
fn a_reference_that_is_not_a_content_address_names_no_blob() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let dir = open.dir().to_path_buf();
    let real = open.write_blob(b"the prompt").expect("write blob");

    // Everything that is not sixty-four lowercase hex digits: a traversal,
    // an absolute path, a device, a directory, the wrong length, the wrong
    // case, an embedded separator, and the empty string.
    let hex = real.as_str().trim_start_matches("sha256:");
    let hostile = [
        "../escape",
        "../../etc/passwd",
        "/dev/zero",
        "/dev/urandom",
        ".",
        "..",
        "",
        "sha256:",
        "a",
        &hex.to_ascii_uppercase(),
        &format!("{hex}/extra"),
        &format!("{hex} "),
        &format!("0{hex}"),
    ];
    for name in hostile {
        let blob = BlobRef::new(format!("sha256:{name}"));
        match open.read_blob(&blob) {
            Err(StoreError::InvalidBlob(reported)) => assert_eq!(reported, blob),
            other => panic!("expected InvalidBlob for {name:?}, got {other:?}"),
        }
    }
    // A prefix other than `sha256:` is not a content address either, and the
    // real blob still reads: the check refuses the shape, not the caller.
    assert!(matches!(
        open.read_blob(&BlobRef::new(format!("md5:{hex}"))),
        Err(StoreError::InvalidBlob(_))
    ));
    assert!(matches!(
        open.read_blob(&BlobRef::new(hex)),
        Err(StoreError::InvalidBlob(_))
    ));
    assert_eq!(open.read_blob(&real).expect("read"), b"the prompt");
    // A directory in the blob's place is an io failure, not a content address
    // the store happily hands back.
    fs::remove_file(dir.join(BLOBS_DIR).join(hex)).expect("remove the blob");
    fs::create_dir(dir.join(BLOBS_DIR).join(hex)).expect("a directory in its place");
    assert!(matches!(open.read_blob(&real), Err(StoreError::Io { .. })));
}

#[test]
fn the_index_moves_status_with_the_turn() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let events = open.sink(Arc::new(DiscardEvents));

    events
        .write(Event::committed(
            2,
            "2026-12-09T10:00:01.000Z",
            CommittedPayload::TurnStarted {
                turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
            },
        ))
        .expect("write");
    assert_eq!(open.meta().status, SessionStatus::Active);

    events
        .write(Event::committed(
            3,
            "2026-12-09T10:00:02.000Z",
            CommittedPayload::TurnFinished {
                turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
                reason: TurnReason::Interrupted,
                stopped_by: None,
            },
        ))
        .expect("write");
    assert_eq!(open.meta().status, SessionStatus::Interrupted);
}

#[derive(Default)]
struct RecordingSink(Mutex<Vec<Event>>);

impl RecordingSink {
    fn events(&self) -> Vec<Event> {
        self.0.lock().expect("no test poisons the lock").clone()
    }
}

impl EventSink for RecordingSink {
    fn write(&self, event: Event) -> io::Result<()> {
        self.0.lock().expect("no test poisons the lock").push(event);
        Ok(())
    }
}

/// A turn is not handed to the frontend until the log and index are synced:
/// a boundary that cannot sync fails the write and stops at the record.
#[test]
fn a_boundary_that_cannot_sync_is_not_broadcast() {
    let sink = Arc::new(RecordingSink::default());
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let events = open.sink(sink.clone());
    events
        .write(Event::committed(
            1,
            "2026-12-09T10:00:00.000Z",
            CommittedPayload::UserMessage {
                keyed: Vec::new(),
                typed: None,
                drafted: false,
                msg_id: MsgId::from("msg_1"),
                content: Vec::new(),
                steered: false,
                queue_id: None,
            },
        ))
        .expect("write before the boundary");

    let meta = open.dir().join(META_FILE);
    fs::remove_file(&meta).expect("remove the cache");
    fs::create_dir(&meta).expect("a directory where the index goes");
    let error = events
        .write(Event::committed(
            2,
            "2026-12-09T10:00:01.000Z",
            CommittedPayload::TurnFinished {
                turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
                reason: TurnReason::Completed,
                stopped_by: None,
            },
        ))
        .expect_err("a failed boundary sync is an error");
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(
        sink.events().len(),
        1,
        "the turn is not announced before its boundary is durable"
    );
}

/// Every way the store can refuse a caller says what went wrong in one line,
/// and only the failure that wraps the operating system's own keeps it as its
/// source: everything else is the store's own answer.
#[test]
fn every_failure_the_store_reports_says_what_went_wrong() {
    let id = SessionId::from("01J0000000000000000000000A");
    let other = SessionId::from("01J0000000000000000000000B");
    let path = PathBuf::from("/work/sessions/01J/events.jsonl");
    let cases = [
        (StoreError::NotFound(id.clone()), id.as_str()),
        (StoreError::InvalidId(id.clone()), "is not a session id"),
        (
            StoreError::InvalidBlob(BlobRef::new("sha256:../elsewhere")),
            "is not a content address",
        ),
        (
            StoreError::SessionLocked {
                id: id.clone(),
                pid: Some(4242),
            },
            "is open in another servo process (pid 4242)",
        ),
        (
            StoreError::SessionLocked {
                id: id.clone(),
                pid: None,
            },
            "is open in another servo process",
        ),
        (
            StoreError::NotInitialized(id.clone()),
            "was never started: its log has no session.created",
        ),
        (
            StoreError::NothingToResume {
                cwd: "/work".to_owned(),
                only_children: false,
            },
            "no stored session in /work",
        ),
        (
            StoreError::NothingToResume {
                cwd: "/work".to_owned(),
                only_children: true,
            },
            "only child sessions are stored there",
        ),
        (
            StoreError::Ambiguous {
                prefix: "01J".to_owned(),
                matches: vec![id.clone(), other.clone()],
            },
            "names more than one session",
        ),
        (
            StoreError::Corrupt {
                path: path.clone(),
                reason: "a torn line".to_owned(),
            },
            "a torn line",
        ),
    ];
    for (error, expected) in cases {
        let said = error.to_string();
        assert!(
            said.contains(expected),
            "{said:?} does not say {expected:?}"
        );
        assert!(
            std::error::Error::source(&error).is_none(),
            "{said} is the store's own answer"
        );
    }
    assert!(
        StoreError::Ambiguous {
            prefix: "01J".to_owned(),
            matches: vec![id.clone(), other.clone()],
        }
        .to_string()
        .contains(&format!("{id}, {other}")),
        "a person is told every id the prefix could mean"
    );

    let wrapped = StoreError::io(&path, io::Error::from(io::ErrorKind::PermissionDenied));
    assert!(
        wrapped.to_string().contains(&path.display().to_string()),
        "{wrapped} names the file it could not touch"
    );
    assert!(
        std::error::Error::source(&wrapped).is_some(),
        "the operating system's reason is kept rather than flattened"
    );
}

/// A prefix is answered from the directory names alone, so a file that starts
/// the same way is not a session and does not make the prefix ambiguous.
#[test]
fn a_prefix_names_a_directory_and_ignores_a_file_beside_it() {
    let (home, store) = store();
    match store.resolve("01J") {
        Err(StoreError::NotFound(id)) => assert_eq!(id.as_str(), "01J"),
        other => panic!("expected NotFound, got {other:?}"),
    }

    let (id, _dir) = leftover(&store);
    let prefix = &id.as_str()[..8];
    assert_eq!(
        store
            .resolve(prefix)
            .expect("the one session it starts")
            .as_str(),
        id.as_str()
    );

    // A file whose name starts with the same prefix is skipped rather than
    // counted, so the prefix still names exactly one session.
    fs::write(store.root().join(format!("{id}zzz")), b"not a session").expect("write");
    assert_eq!(
        store.resolve(prefix).expect("still one session").as_str(),
        id.as_str()
    );
    assert!(home.path().exists());
}

/// A session says where it keeps everything it owns, and the outcomes a
/// resume reached can be read, written and forgotten before the log is.
#[test]
fn a_session_says_where_it_keeps_what_it_owns() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let dir = open.dir().to_path_buf();
    assert_eq!(open.outputs_dir(), dir.join(OUTPUTS_DIR));
    assert_eq!(open.run_dir(), dir.join(RUN_DIR));
    assert_eq!(open.bin_dir(), dir.join(BIN_DIR));

    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    drop(events);
    assert_eq!(
        store.committed(&id).expect("read without the lock").len(),
        1,
        "a reader that must not disturb the session reads the log it wrote"
    );

    assert!(
        open.log().events == open.events(),
        "the handle can say what a resume would be given"
    );

    // The append half of the sink records without handing the event on.
    let only = Arc::clone(&open).append_only();
    only.write(user(2, "kept")).expect("write");
    assert_eq!(
        store.committed(&id).expect("read").len(),
        2,
        "the log took it"
    );
    drop(only);
    drop(open);

    // The same questions asked of a session that has not been read yet.
    let locked = store.lock_only(&id).expect("lock");
    assert_eq!(locked.dir(), dir.as_path());
    assert_eq!(locked.run_dir(), dir.join(RUN_DIR));
    assert!(
        locked.pending_reaped().expect("read").is_empty(),
        "nothing has been left running yet"
    );
    locked
        .remember_reaped(&[(Reaped::Gone, None)])
        .expect("remember");
    let remembered = locked.pending_reaped().expect("read");
    assert!(
        matches!(remembered.as_slice(), [(Reaped::Gone, None)]),
        "what this process reached is written where the next resume looks: {remembered:?}"
    );
}

/// Every reason a turn ends moves the index, and a model switch replaces the
/// one the session started on: a listing shows where the session is now.
#[test]
fn every_turn_outcome_and_model_switch_reaches_the_index() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let events = open.sink(Arc::new(DiscardEvents));
    let turn = || servo_agent_plugin_sdk::TurnId::from("turn_1");

    for (seq, reason, expected) in [
        (2, TurnReason::Completed, SessionStatus::Idle),
        (4, TurnReason::Stopped, SessionStatus::Idle),
        (6, TurnReason::Interrupted, SessionStatus::Interrupted),
        (8, TurnReason::Error, SessionStatus::Error),
    ] {
        events
            .write(Event::committed(
                seq,
                "2026-12-09T10:00:01.000Z",
                CommittedPayload::TurnStarted { turn_id: turn() },
            ))
            .expect("write");
        events
            .write(Event::committed(
                seq + 1,
                "2026-12-09T10:00:02.000Z",
                CommittedPayload::TurnFinished {
                    turn_id: turn(),
                    reason,
                    stopped_by: None,
                },
            ))
            .expect("write");
        assert_eq!(open.meta().status, expected, "after a turn that {reason:?}");
    }

    events
        .write(Event::committed(
            10,
            "2026-12-09T10:00:03.000Z",
            CommittedPayload::ModelChanged {
                api: "chat_completions".to_owned(),
                provider: "other".to_owned(),
                model: "other/model".to_owned(),
                reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
                from: None,
                error_kind: None,
            },
        ))
        .expect("write");
    assert_eq!(
        open.meta().model,
        "other/model",
        "the list shows the model the session is on, not the one it started on"
    );
    assert_eq!(open.meta().provider, "other");

    events
        .write(Event::committed(
            11,
            "2026-12-09T10:00:04.000Z",
            CommittedPayload::ModelChanged {
                api: "messages".to_owned(),
                provider: "backup".to_owned(),
                model: "backup/model".to_owned(),
                reason: servo_agent_plugin_sdk::ModelChangeReason::Backup,
                from: Some(servo_agent_plugin_sdk::ModelRef::new(
                    "other",
                    "other/model",
                )),
                error_kind: Some(servo_agent_plugin_sdk::ErrorKind::new("overloaded")),
            },
        ))
        .expect("write");
    assert_eq!(
        open.meta().model,
        "other/model",
        "a resume starts on the model the owner chose, not on the backup it ended on"
    );
}

#[test]
fn a_reload_reaches_the_index_with_the_api_it_moved_to_and_dates_the_session() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let dir = open.dir().to_path_buf();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    let reloaded = |seq, ts, api: Option<&str>| {
        Event::committed(
            seq,
            ts,
            CommittedPayload::SessionReloaded {
                system_prompt_layout: None,
                system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("abc"),
                system_prompt_blob: servo_agent_plugin_sdk::BlobRef::new("sha256:abc"),
                plugins: Vec::new(),
                api: api.map(str::to_owned),
                executor: None,
                reasoning_effort_cleared: false,
            },
        )
    };

    events
        .write(reloaded(2, "2026-12-09T10:00:01.000Z", Some("other_api")))
        .expect("write");
    assert_eq!(open.meta().api, "other_api");
    assert_eq!(open.meta().updated_at, "2026-12-09T10:00:01.000Z");

    // A record that names no api leaves what the index holds, but it is
    // still activity and moves the date.
    events
        .write(reloaded(3, "2026-12-09T10:00:02.000Z", None))
        .expect("write");
    let live = open.meta();
    assert_eq!(live.api, "other_api");
    assert_eq!(live.updated_at, "2026-12-09T10:00:02.000Z");
    drop(events);
    drop(open);

    fs::remove_file(dir.join(META_FILE)).expect("remove the index");
    assert_eq!(store.open(&id).expect("open").meta(), live, "rebuilt");
}

/// A cache rebuilt from a log whose last turn was cut short reads the same way
/// the incremental path left it: the ending the turn recorded is the status.
#[test]
fn a_rebuilt_cache_says_how_the_last_turn_ended() {
    for (reason, expected) in [
        (TurnReason::Interrupted, SessionStatus::Interrupted),
        (TurnReason::Error, SessionStatus::Error),
    ] {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        append(
            &dir,
            &jsonl(&[
                created(&id, "/work"),
                Event::committed(
                    2,
                    "2026-12-09T10:00:01.000Z",
                    CommittedPayload::TurnStarted {
                        turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
                    },
                ),
                Event::committed(
                    3,
                    "2026-12-09T10:00:02.000Z",
                    CommittedPayload::TurnFinished {
                        turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
                        reason,
                        stopped_by: None,
                    },
                ),
            ]),
        );

        let rebuilt = store.open(&id).expect("open");
        assert_eq!(
            rebuilt.meta().status,
            expected,
            "a turn that ended {reason:?}"
        );
    }
}

#[test]
fn session_file_access_refuses_symlinks() {
    let (home, store) = store();
    let outside = home.path().join("outside.txt");
    fs::write(&outside, b"precious\n").expect("outside file");

    let (id, dir) = leftover(&store);
    std::os::unix::fs::symlink(&outside, dir.join(EVENTS_FILE)).expect("events symlink");
    match store.open(&id) {
        Err(StoreError::Io { path, .. }) => assert_eq!(path, dir.join(EVENTS_FILE)),
        other => panic!("expected the events symlink to be refused, got {other:?}"),
    }
    assert_eq!(fs::read(&outside).expect("outside file"), b"precious\n");

    let (id, dir) = leftover(&store);
    std::os::unix::fs::symlink(&outside, dir.join(LOCK_FILE)).expect("lock symlink");
    match store.open(&id) {
        Err(StoreError::Io { path, .. }) => assert_eq!(path, dir.join(LOCK_FILE)),
        other => panic!("expected the lock symlink to be refused, got {other:?}"),
    }
    assert_eq!(fs::read(&outside).expect("outside file"), b"precious\n");

    let session = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = session.meta().id.clone();
    let dir = session.dir().to_path_buf();
    std::os::unix::fs::symlink(&outside, dir.join(EVENTS_FILE)).expect("events symlink");
    let sink = session.append_only();
    sink.write(created(&id, "/work"))
        .expect_err("the log sink refuses a symlink");
    assert_eq!(fs::read(&outside).expect("outside file"), b"precious\n");
}

/// The event log a v0.9.0 build writes. Each shipped release contributes
/// one file under `tests/fixtures/logs/`; adding a schema version must keep
/// every earlier release readable through the store's public reads.
const GOLDEN_V0_9_0: &[u8] = include_bytes!("../../tests/fixtures/logs/0.9.0.jsonl");
const GOLDEN_V0_10_0: &[u8] = include_bytes!("../../tests/fixtures/logs/0.10.0.jsonl");
/// One line per release since 0.11.1, added by `scripts/prepare-release.py`.
const RECORDED_LOGS: &[(&str, &[u8])] = &[
    (
        "0.11.1",
        include_bytes!("../../tests/fixtures/logs/0.11.1.jsonl"),
    ),
    (
        "0.11.2",
        include_bytes!("../../tests/fixtures/logs/0.11.2.jsonl"),
    ),
    (
        "0.11.3",
        include_bytes!("../../tests/fixtures/logs/0.11.3.jsonl"),
    ),
    (
        "0.12.0",
        include_bytes!("../../tests/fixtures/logs/0.12.0.jsonl"),
    ),
    (
        "0.13.0",
        include_bytes!("../../tests/fixtures/logs/0.13.0.jsonl"),
    ),
    (
        "0.14.0",
        include_bytes!("../../tests/fixtures/logs/0.14.0.jsonl"),
    ),
    (
        "0.15.0",
        include_bytes!("../../tests/fixtures/logs/0.15.0.jsonl"),
    ),
    (
        "0.16.0",
        include_bytes!("../../tests/fixtures/logs/0.16.0.jsonl"),
    ),
    (
        "0.17.0",
        include_bytes!("../../tests/fixtures/logs/0.17.0.jsonl"),
    ),
    (
        "0.18.0",
        include_bytes!("../../tests/fixtures/logs/0.18.0.jsonl"),
    ),
    (
        "0.18.1",
        include_bytes!("../../tests/fixtures/logs/0.18.1.jsonl"),
    ),
    (
        "0.19.0",
        include_bytes!("../../tests/fixtures/logs/0.19.0.jsonl"),
    ),
    (
        "0.20.0-rc.1",
        include_bytes!("../../tests/fixtures/logs/0.20.0-rc.1.jsonl"),
    ),
    (
        "0.20.0-rc.2",
        include_bytes!("../../tests/fixtures/logs/0.20.0-rc.2.jsonl"),
    ),
    (
        "0.20.0",
        include_bytes!("../../tests/fixtures/logs/0.20.0.jsonl"),
    ),
    (
        "0.21.0",
        include_bytes!("../../tests/fixtures/logs/0.21.0.jsonl"),
    ),
    (
        "0.22.0",
        include_bytes!("../../tests/fixtures/logs/0.22.0.jsonl"),
    ),
    (
        "0.23.0",
        include_bytes!("../../tests/fixtures/logs/0.23.0.jsonl"),
    ),
    (
        "0.24.0",
        include_bytes!("../../tests/fixtures/logs/0.24.0.jsonl"),
    ),
    (
        "0.24.1",
        include_bytes!("../../tests/fixtures/logs/0.24.1.jsonl"),
    ),
    (
        "0.25.0",
        include_bytes!("../../tests/fixtures/logs/0.25.0.jsonl"),
    ),
    (
        "0.26.0",
        include_bytes!("../../tests/fixtures/logs/0.26.0.jsonl"),
    ),
    (
        "0.26.1",
        include_bytes!("../../tests/fixtures/logs/0.26.1.jsonl"),
    ),
    (
        "0.27.0",
        include_bytes!("../../tests/fixtures/logs/0.27.0.jsonl"),
    ),
    (
        "0.28.0",
        include_bytes!("../../tests/fixtures/logs/0.28.0.jsonl"),
    ),
    (
        "0.29.0",
        include_bytes!("../../tests/fixtures/logs/0.29.0.jsonl"),
    ),
    (
        "0.30.0",
        include_bytes!("../../tests/fixtures/logs/0.30.0.jsonl"),
    ),
    (
        "0.31.0",
        include_bytes!("../../tests/fixtures/logs/0.31.0.jsonl"),
    ),
    (
        "0.31.1",
        include_bytes!("../../tests/fixtures/logs/0.31.1.jsonl"),
    ),
    (
        "0.32.0",
        include_bytes!("../../tests/fixtures/logs/0.32.0.jsonl"),
    ),
    (
        "0.33.0",
        include_bytes!("../../tests/fixtures/logs/0.33.0.jsonl"),
    ),
    (
        "0.33.1",
        include_bytes!("../../tests/fixtures/logs/0.33.1.jsonl"),
    ),
    (
        "0.33.2",
        include_bytes!("../../tests/fixtures/logs/0.33.2.jsonl"),
    ),
    (
        "0.34.0",
        include_bytes!("../../tests/fixtures/logs/0.34.0.jsonl"),
    ),
    (
        "0.35.0",
        include_bytes!("../../tests/fixtures/logs/0.35.0.jsonl"),
    ),
    (
        "0.36.0",
        include_bytes!("../../tests/fixtures/logs/0.36.0.jsonl"),
    ),
    (
        "0.37.0",
        include_bytes!("../../tests/fixtures/logs/0.37.0.jsonl"),
    ),
];

/// Seed a session directory with a release's log and the one blob its
/// `session.created` cites.
fn golden_session(store: &SessionStore) -> (SessionId, PathBuf) {
    let id = SessionId::from("01J00000000000000000000000");
    let dir = store.dir(&id).expect("a session path");
    fs::create_dir_all(dir.join(BLOBS_DIR)).expect("blobs dir");
    fs::write(dir.join(BLOBS_DIR).join("a".repeat(64)), "the prompt").expect("a blob");
    fs::write(dir.join(BLOBS_DIR).join("e".repeat(64)), "the tools").expect("a blob");
    fs::write(dir.join(EVENTS_FILE), GOLDEN_V0_9_0).expect("a log");
    (id, dir)
}

/// A blob the fixtures cite: content-addressed, as every real one is.
fn blob(dir: &Path, text: &str) -> String {
    let name = sha256_hex(text.as_bytes()).as_str().to_owned();
    fs::create_dir_all(dir.join(BLOBS_DIR)).expect("blobs");
    fs::write(dir.join(BLOBS_DIR).join(&name), text).expect("a blob");
    format!("sha256:{name}")
}

/// A stored session with two finished turns: the first ran a command whose
/// output was saved under its old `call_` name, the second answered with a
/// reply blob, and a model change sits between them.
fn forkable(store: &SessionStore) -> (SessionId, PathBuf) {
    let (id, dir) = leftover(store);
    let prompt = blob(&dir, "the prompt");
    let reply = blob(&dir, "the reply");
    fs::create_dir_all(dir.join(OUTPUTS_DIR)).expect("outputs");
    fs::write(dir.join(OUTPUTS_DIR).join("call_1.txt"), "full output").expect("a spill");
    let spill = dir.join(OUTPUTS_DIR).join("call_1.txt");
    let records = [
        serde_json::json!({"type": "session.created", "schema_version": 1,
                "session_id": id, "depth": 0, "cwd": "/work", "model": "m", "provider": "p",
                "api": "chat_completions", "executor": "none", "servo_version": "0.0.0",
                "plugins": [], "system_prompt_sha256": "abc", "system_prompt_blob": prompt}),
        serde_json::json!({"type": "user.message", "msg_id": "msg_1",
                "content": [{"type": "text", "text": "first"}]}),
        serde_json::json!({"type": "turn.started", "turn_id": "turn_2"}),
        serde_json::json!({"type": "tool.finished", "call_id": "call_1", "exit_code": 0,
                "timed_out": false, "interrupted": false, "shell_reset": false,
                "duration_ms": 1, "output_inline": "full; full output: $SESSION/outputs/call_1.txt",
                "output_path": spill.display().to_string(), "output_bytes": 11,
                "output_lines": 1, "binary": false}),
        serde_json::json!({"type": "turn.finished", "turn_id": "turn_2", "reason": "completed"}),
        serde_json::json!({"type": "model.changed", "provider": "p", "model": "other",
                "api": "chat_completions"}),
        serde_json::json!({"type": "user.message", "msg_id": "msg_3",
                "content": [{"type": "text", "text": "second"}]}),
        serde_json::json!({"type": "turn.started", "turn_id": "turn_4"}),
        serde_json::json!({"type": "model.response", "req_id": "req_5", "msg_id": "msg_6",
                "text": "done", "tool_calls": [], "finish_reason": "stop",
                "usage": {"input_tokens": 1, "output_tokens": 1}, "latency_ms": 1,
                "reply_blob": reply, "interrupted": false}),
        serde_json::json!({"type": "turn.finished", "turn_id": "turn_4", "reason": "completed"}),
    ];
    let events: Vec<Event> = records
        .into_iter()
        .enumerate()
        .map(|(index, mut record)| {
            record["seq"] = serde_json::json!(index + 1);
            record["ts"] = serde_json::json!(format!("2026-12-18T10:00:{index:02}.000Z"));
            serde_json::from_value(record).expect("a record")
        })
        .collect();
    append(&dir, &jsonl(&events));
    (id, dir)
}

fn last_kind(dir: &Path) -> String {
    let log = fs::read_to_string(dir.join(EVENTS_FILE)).expect("the log");
    let last = log.lines().last().expect("a record");
    let record: serde_json::Value = serde_json::from_str(last).expect("a record");
    record["type"].as_str().expect("a type").to_owned()
}

#[test]
fn a_rename_is_the_title_a_listing_shows_and_a_resume_reads() {
    let (_home, store) = store();
    let (id, dir) = forkable(&store);

    let title = store.rename(&id, "  fix the parser \n").expect("a rename");
    assert_eq!(title, "fix the parser");
    assert_eq!(last_kind(&dir), "session.renamed");
    let events = store.committed(&id).expect("the log");
    assert_eq!(events.len(), 11, "one record, numbered after the last");
    assert_eq!(events[10].seq(), Some(11));

    let listed = store.list(None).expect("a listing");
    assert_eq!(listed.entries[0].title.as_deref(), Some("fix the parser"));
    assert_eq!(
        read_meta(&dir).expect("the index").title.as_deref(),
        Some("fix the parser")
    );
    // The log is the record: an index that is gone is rebuilt to the same name.
    fs::remove_file(dir.join(META_FILE)).expect("remove the index");
    let reopened = store.open(&id).expect("open");
    assert_eq!(reopened.meta().title.as_deref(), Some("fix the parser"));
}

#[test]
fn the_latest_name_wins() {
    let (_home, store) = store();
    let (id, _dir) = forkable(&store);
    store.rename(&id, "first name").expect("a rename");
    store.rename(&id, "second name").expect("a rename");
    let meta = store.open(&id).expect("open").meta();
    assert_eq!(meta.title.as_deref(), Some("second name"));
}

#[test]
fn a_long_name_is_cut_to_the_length_a_title_is_shown_at() {
    let (_home, store) = store();
    let (id, _dir) = forkable(&store);
    let title = store
        .rename(&id, &"n".repeat(TITLE_CHARS + 20))
        .expect("a rename");
    assert_eq!(title.chars().count(), TITLE_CHARS);
    assert!(title.ends_with('…'), "{title}");
}

#[test]
fn a_name_is_not_activity() {
    let (_home, store) = store();
    let (id, dir) = forkable(&store);
    let before = store.open(&id).expect("open").meta().updated_at;
    assert_eq!(before, "2026-12-18T10:00:09.000Z");

    store.rename(&id, "an old session").expect("a rename");

    assert_eq!(
        store.open(&id).expect("open").meta().updated_at,
        before,
        "the session keeps the date of its last turn"
    );
    assert_eq!(
        last_activity(&dir).as_deref(),
        Some("2026-12-18T10:00:09.000Z"),
        "and a bare resume still dates it by the turn, not the name"
    );
}

#[test]
fn a_live_session_that_is_renamed_updates_its_index_and_not_its_date() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let events = open.sink(Arc::new(DiscardEvents));
    events.write(created(&id, "/work")).expect("write");
    events
        .write(user(2, "the first thing said"))
        .expect("write");
    let dated = open.meta().updated_at;

    events
        .write(Event::committed(
            3,
            "2026-12-20T10:00:00.000Z",
            CommittedPayload::SessionRenamed {
                title: "a name".to_owned(),
                generated: false,
            },
        ))
        .expect("write");

    let meta = open.meta();
    assert_eq!(meta.title.as_deref(), Some("a name"));
    assert_eq!(meta.updated_at, dated);
}

fn renamed(seq: u64, title: &str, generated: bool) -> Event {
    Event::committed(
        seq,
        "2026-12-20T10:00:00.000Z",
        CommittedPayload::SessionRenamed {
            title: title.to_owned(),
            generated,
        },
    )
}

/// A session with its first message, written through the sink the way a live
/// one is, followed by `after`.
fn titled_live(store: &SessionStore, after: &[Event]) -> (SessionId, SessionMeta, PathBuf) {
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let sink = open.sink(Arc::new(DiscardEvents));
    sink.write(created(&id, "/work")).expect("write");
    sink.write(user(2, "the first thing said")).expect("write");
    for event in after {
        sink.write(event.clone()).expect("write");
    }
    let meta = open.meta();
    let dir = open.dir().to_path_buf();
    drop(sink);
    drop(open);
    (id, meta, dir)
}

/// A command a person ran is activity, unlike a rename: the session the
/// listing shows as newest is the one they last did something in.
#[test]
fn a_persons_command_dates_the_session_live_and_after_a_rebuild() {
    let (_home, store) = store();
    let ran = Event::committed(
        3,
        "2026-12-21T10:00:00.000Z",
        CommittedPayload::ShellFinished {
            shell_id: CallId::from("shell_3"),
            msg_id: MsgId::from("msg_4"),
            command: "make".to_owned(),
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(1, String::new())
                .with_exit_code(Some(0))
                .with_signal(None)
                .with_timed_out(false)
                .with_interrupted(false)
                .with_output_path(None)
                .with_output_bytes(0)
                .with_output_lines(0)
                .with_binary(false),
        },
    );
    let (id, live, dir) = titled_live(&store, &[ran]);
    assert_eq!(live.updated_at, "2026-12-21T10:00:00.000Z", "live");

    fs::remove_file(dir.join(META_FILE)).expect("remove the index");
    assert_eq!(
        store.open(&id).expect("open").meta().updated_at,
        "2026-12-21T10:00:00.000Z",
        "rebuilt"
    );
}

/// The live cache and a rebuild run the same projection, including for the
/// events the live path used to ignore, and for a rename that is not
/// activity.
#[test]
fn live_metadata_matches_a_rebuild_across_every_projection_rule() {
    let (_home, store) = store();
    let open = Arc::new(store.create(new_session("/work")).expect("create"));
    let id = open.meta().id.clone();
    let dir = open.dir().to_path_buf();
    let sink = open.sink(Arc::new(DiscardEvents));
    let at = |seq, seconds| {
        Event::committed(
            seq,
            format!("2026-12-09T10:00:{seconds:02}.000Z"),
            CommittedPayload::ReasoningChanged {
                reasoning_effort: None,
            },
        )
    };
    let turn = |seq, seconds, payload| {
        Event::committed(seq, format!("2026-12-09T10:00:{seconds:02}.000Z"), payload)
    };

    sink.write(created(&id, "/work")).expect("write");
    sink.write(turn(
        2,
        1,
        CommittedPayload::SessionResumed {
            system_prompt_layout: None,
            schema_version: servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION,
            recovered_events: 1,
            dropped_bytes: 0,
            servo_version: "1.2.3".to_owned(),
            system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("abc"),
            system_prompt_blob: servo_agent_plugin_sdk::BlobRef::new("sha256:abc"),
            model: Some("m2".to_owned()),
            provider: Some("p2".to_owned()),
            reasoning_effort: None,
            executor: None,
        },
    ))
    .expect("write");
    sink.write(turn(
        3,
        2,
        CommittedPayload::ModelChanged {
            api: "api3".to_owned(),
            provider: "p3".to_owned(),
            model: "m3".to_owned(),
            reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
            from: None,
            error_kind: None,
        },
    ))
    .expect("write");
    sink.write(turn(
        4,
        3,
        CommittedPayload::SessionReloaded {
            system_prompt_layout: None,
            system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("abc"),
            system_prompt_blob: servo_agent_plugin_sdk::BlobRef::new("sha256:abc"),
            plugins: Vec::new(),
            api: Some("api4".to_owned()),
            executor: None,
            reasoning_effort_cleared: false,
        },
    ))
    .expect("write");
    sink.write(turn(
        5,
        4,
        CommittedPayload::TurnStarted {
            turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
        },
    ))
    .expect("write");
    sink.write(turn(
        6,
        5,
        CommittedPayload::TurnFinished {
            turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
            reason: TurnReason::Error,
            stopped_by: None,
        },
    ))
    .expect("write");
    sink.write(turn(
        7,
        6,
        CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from("msg_7"),
            content: vec![ContentPart::Text {
                text: "first thing said".to_owned(),
            }],
            steered: false,
            queue_id: None,
        },
    ))
    .expect("write");
    sink.write(renamed(8, "Generated", true)).expect("write");
    sink.write(renamed(9, "mine", false)).expect("write");
    sink.write(renamed(10, "Later generated", true))
        .expect("write");
    sink.write(turn(
        11,
        7,
        CommittedPayload::SessionReloaded {
            system_prompt_layout: None,
            system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("abc"),
            system_prompt_blob: servo_agent_plugin_sdk::BlobRef::new("sha256:abc"),
            plugins: Vec::new(),
            api: None,
            executor: None,
            reasoning_effort_cleared: false,
        },
    ))
    .expect("write");
    sink.write(at(12, 8)).expect("write");
    sink.write(turn(
        13,
        9,
        CommittedPayload::TurnStarted {
            turn_id: servo_agent_plugin_sdk::TurnId::from("turn_2"),
        },
    ))
    .expect("write");
    sink.write(turn(
        14,
        10,
        CommittedPayload::TurnFinished {
            turn_id: servo_agent_plugin_sdk::TurnId::from("turn_2"),
            reason: TurnReason::Interrupted,
            stopped_by: None,
        },
    ))
    .expect("write");

    let live = open.meta();
    assert_eq!(live.api, "api4", "a reload without an api keeps it");
    assert_eq!(live.title.as_deref(), Some("mine"));
    assert_eq!(live.status, SessionStatus::Interrupted);
    assert_eq!(live.updated_at, "2026-12-09T10:00:10.000Z");
    assert_eq!(live.model, "m3");
    assert_eq!(live.provider, "p3");
    assert_eq!(live.servo_version, "1.2.3");
    drop(sink);
    drop(open);

    fs::remove_file(dir.join(META_FILE)).expect("remove the index");
    assert_eq!(
        store.open(&id).expect("open").meta(),
        live,
        "the rebuilt entry is the projection the live cache applied"
    );
}

#[test]
fn a_generated_title_replaces_the_first_message_and_survives_a_rebuild() {
    let (_home, store) = store();
    let (id, live, dir) = titled_live(&store, &[renamed(3, "Parser rewrite", true)]);
    assert_eq!(live.title.as_deref(), Some("Parser rewrite"));
    assert_eq!(live.updated_at, "2026-12-09T10:00:01.000Z", "not activity");

    fs::remove_file(dir.join(META_FILE)).expect("remove the index");
    let rebuilt = store.open(&id).expect("open").meta();
    assert_eq!(rebuilt.title.as_deref(), Some("Parser rewrite"));
}

#[test]
fn a_generated_title_never_replaces_a_name_a_person_gave() {
    let (_home, store) = store();
    // The person's name lands first and the summarizer answers after it.
    let (id, live, dir) = titled_live(
        &store,
        &[renamed(3, "mine", false), renamed(4, "Generated", true)],
    );
    assert_eq!(live.title.as_deref(), Some("mine"), "live");
    fs::remove_file(dir.join(META_FILE)).expect("remove the index");
    assert_eq!(
        store.open(&id).expect("open").meta().title.as_deref(),
        Some("mine"),
        "rebuilt"
    );
}

#[test]
fn a_name_a_person_gives_after_a_generated_one_replaces_it() {
    let (_home, store) = store();
    let (id, live, dir) = titled_live(
        &store,
        &[renamed(3, "Generated", true), renamed(4, "mine", false)],
    );
    assert_eq!(live.title.as_deref(), Some("mine"));
    fs::remove_file(dir.join(META_FILE)).expect("remove the index");
    assert_eq!(
        store.open(&id).expect("open").meta().title.as_deref(),
        Some("mine")
    );
}

#[test]
fn a_resumed_session_remembers_that_a_person_named_it() {
    let (_home, store) = store();
    let (id, _live, _dir) = titled_live(&store, &[renamed(3, "mine", false)]);
    // A later generated record, written by another process into the log,
    // does not replace the name once the session is opened again.
    let open = Arc::new(store.open(&id).expect("open"));
    open.append_only()
        .write(renamed(4, "Generated", true))
        .expect("write");
    assert_eq!(open.meta().title.as_deref(), Some("mine"));
}

#[test]
fn a_bad_name_is_refused_before_the_session_is_touched() {
    let (_home, store) = store();
    let (id, dir) = forkable(&store);
    let before = fs::read(dir.join(EVENTS_FILE)).expect("the log");

    assert!(matches!(
        store.rename(&id, "  "),
        Err(StoreError::Name(NameRefusal::Empty))
    ));
    assert!(matches!(
        store.rename(&id, "two\nlines"),
        Err(StoreError::Name(NameRefusal::Control))
    ));
    assert_eq!(fs::read(dir.join(EVENTS_FILE)).expect("the log"), before);
    store.open(&id).expect("the session was never locked");
}

#[test]
fn a_session_another_process_holds_is_not_renamed() {
    let (_home, store) = store();
    let (id, dir) = forkable(&store);
    let held = store.open(&id).expect("open");
    let before = fs::read(dir.join(EVENTS_FILE)).expect("the log");

    assert!(matches!(
        store.rename(&id, "a name"),
        Err(StoreError::SessionLocked { .. })
    ));
    assert_eq!(fs::read(dir.join(EVENTS_FILE)).expect("the log"), before);
    drop(held);
}

#[test]
fn a_session_that_never_started_is_not_renamed() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    assert!(matches!(
        store.rename(&id, "a name"),
        Err(StoreError::NotInitialized(_))
    ));
    assert!(!dir.join(EVENTS_FILE).exists(), "nothing was written");
    assert!(matches!(
        store.rename(&SessionId::from("nope"), "a name"),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn a_torn_tail_is_repaired_before_a_rename_follows_it() {
    let (_home, store) = store();
    let (id, dir) = forkable(&store);
    append(&dir, br#"{"seq":11,"type":"user.mess"#);

    store.rename(&id, "after the tear").expect("a rename");

    let events = store.committed(&id).expect("a log that parses");
    assert_eq!(events.len(), 11);
    assert_eq!(events[10].seq(), Some(11));
    assert!(matches!(
        events[10].payload,
        EventPayload::SessionRenamed { .. }
    ));
}

#[test]
fn a_fork_keeps_the_name_its_source_had_at_the_turn() {
    let (_home, store) = store();
    let (id, _dir) = forkable(&store);
    store.rename(&id, "the name").expect("a rename");

    let forked = store.fork(&id, None).expect("a fork");

    let meta = store.open(&forked.id).expect("open the fork").meta();
    assert_eq!(meta.title.as_deref(), Some("the name"));
    assert!(meta.forked_from.is_some());
}

/// A session that opened with one prompt and then sent a request with another,
/// the way a hook that replaces the prompt leaves it: the second is named only
/// by the hash on the request.
fn hooked(store: &SessionStore, store_the_prompt: bool) -> SessionId {
    let (id, dir) = leftover(store);
    let opening = blob(&dir, "the opening prompt");
    let sent = if store_the_prompt {
        blob(&dir, "the prompt a hook put there")
    } else {
        format!("sha256:{}", sha256_hex(b"the prompt a hook put there"))
    };
    let records = [
        serde_json::json!({"type": "session.created", "schema_version": 1,
                "session_id": id, "depth": 0, "cwd": "/work", "model": "m", "provider": "p",
                "api": "chat_completions", "executor": "none", "servo_version": "0.0.0",
                "plugins": [], "system_prompt_sha256": "abc", "system_prompt_blob": opening}),
        serde_json::json!({"type": "user.message", "msg_id": "msg_1",
                "content": [{"type": "text", "text": "ask"}]}),
        serde_json::json!({"type": "turn.started", "turn_id": "turn_2"}),
        serde_json::json!({"type": "model.request", "turn_id": "turn_2", "req_id": "req_3",
                "attempt": 1, "provider": "p", "api": "chat_completions",
                "encoder_version": 1, "model": "m", "message_ids": ["msg_1"], "params": {},
                "system_prompt_sha256": sent.trim_start_matches("sha256:"),
                "body_sha256": "def", "body_len": 1}),
        serde_json::json!({"type": "turn.finished", "turn_id": "turn_2", "reason": "completed"}),
    ];
    let events: Vec<Event> = records
        .into_iter()
        .enumerate()
        .map(|(index, mut record)| {
            record["seq"] = serde_json::json!(index + 1);
            record["ts"] = serde_json::json!("2026-12-18T10:00:00.000Z");
            serde_json::from_value(record).expect("a record")
        })
        .collect();
    append(&dir, &jsonl(&events));
    id
}

/// A session whose first result named its saved output by the whole path into
/// the session, the way a log from before `$SESSION` naming does.
fn absolute_spill(store: &SessionStore, inline: impl Fn(&Path) -> String) -> SessionId {
    let (id, dir) = leftover(store);
    let prompt = blob(&dir, "the prompt");
    fs::create_dir_all(dir.join(OUTPUTS_DIR)).expect("outputs");
    let spill = dir.join(OUTPUTS_DIR).join("call_1.txt");
    fs::write(&spill, "full output").expect("a spill");
    let records = [
        serde_json::json!({"type": "session.created", "schema_version": 1,
                "session_id": id, "depth": 0, "cwd": "/work", "model": "m", "provider": "p",
                "api": "chat_completions", "executor": "none", "servo_version": "0.0.0",
                "plugins": [], "system_prompt_sha256": "abc", "system_prompt_blob": prompt}),
        serde_json::json!({"type": "user.message", "msg_id": "msg_1",
                "content": [{"type": "text", "text": "first"}]}),
        serde_json::json!({"type": "turn.started", "turn_id": "turn_2"}),
        serde_json::json!({"type": "tool.finished", "call_id": "call_1", "exit_code": 0,
                "timed_out": false, "interrupted": false, "shell_reset": false,
                "duration_ms": 1, "output_inline": inline(&spill),
                "output_path": spill.display().to_string(), "output_bytes": 11,
                "output_lines": 1, "binary": false}),
        serde_json::json!({"type": "turn.finished", "turn_id": "turn_2", "reason": "completed"}),
    ];
    let events: Vec<Event> = records
        .into_iter()
        .enumerate()
        .map(|(index, mut record)| {
            record["seq"] = serde_json::json!(index + 1);
            record["ts"] = serde_json::json!("2026-12-18T10:00:00.000Z");
            serde_json::from_value(record).expect("a record")
        })
        .collect();
    append(&dir, &jsonl(&events));
    id
}

/// The words the model read name the source's file, and they cannot be changed
/// without changing the request they were sent in, so a fork would copy the file
/// and still send the model to the source's. It is refused, and nothing is made.
#[test]
fn a_log_that_names_its_saved_output_by_full_path_is_not_forked() {
    let (_home, store) = store();
    let source = absolute_spill(&store, |spill| {
        format!("output omitted; full output: {}", spill.display())
    });
    let before = fs::read_dir(store.root()).expect("the store").count();

    match store.fork(&source, None) {
        Err(StoreError::Fork {
            refusal: ForkRefusal::AbsoluteSpill { path },
            ..
        }) => assert!(path.ends_with("outputs/call_1.txt"), "{path:?}"),
        other => panic!("expected the full path to be refused, got {other:?}"),
    }
    assert_eq!(
        fs::read_dir(store.root()).expect("the store").count(),
        before,
        "no directory was made"
    );
}

/// The same result named through `$SESSION`, as every current log does, forks.
#[test]
fn a_log_that_names_its_saved_output_through_session_is_forked() {
    let (_home, store) = store();
    let source = absolute_spill(&store, |_| {
        "output omitted; full output: $SESSION/outputs/call_1.txt".to_owned()
    });

    let forked = store.fork(&source, None).expect("a fork");

    assert!(
        store
            .dir(&forked.id)
            .expect("the fork's directory")
            .join(OUTPUTS_DIR)
            .join("call_1.txt")
            .is_file()
    );
}

#[test]
fn a_fork_holds_the_prompt_a_request_names_by_its_hash() {
    let (_home, store) = store();
    let source = hooked(&store, true);

    let forked = store.fork(&source, None).expect("a fork");

    let hash = sha256_hex(b"the prompt a hook put there");
    let copied = store
        .dir(&forked.id)
        .expect("the fork's directory")
        .join(BLOBS_DIR)
        .join(hash.as_str());
    assert_eq!(
        fs::read(copied).expect("the prompt is in the fork"),
        b"the prompt a hook put there"
    );
}

#[test]
fn a_request_whose_prompt_is_gone_makes_no_fork() {
    let (_home, store) = store();
    let source = hooked(&store, false);
    let before = fs::read_dir(store.root()).expect("the store").count();

    match store.fork(&source, None) {
        Err(StoreError::Fork {
            refusal: ForkRefusal::Missing { path },
            ..
        }) => assert!(path.ends_with(sha256_hex(b"the prompt a hook put there").as_str())),
        other => panic!("expected a missing prompt, got {other:?}"),
    }
    assert_eq!(
        fs::read_dir(store.root()).expect("the store").count(),
        before,
        "no directory was made"
    );
}

/// The index goes first: whatever can fail there leaves a directory with no log,
/// which is what a discard takes back, and not a session nobody was told of.
#[test]
fn a_fork_whose_index_cannot_be_written_has_no_log() {
    let dir = tempfile::tempdir().expect("a directory");
    fs::create_dir(dir.path().join(META_FILE)).expect("a blocker");
    let id = SessionId::from("fork");
    let events = vec![created(&id, "/work")];

    let records = events.iter().map(LogRecord::Event).collect::<Vec<_>>();
    let failed = publish_fork(dir.path(), &rebuild_meta(&id, &events).0, &records);

    assert!(failed.is_err());
    assert!(
        !dir.path().join(EVENTS_FILE).exists(),
        "the log was not published"
    );
}

#[test]
fn a_published_fork_has_its_index_and_its_log() {
    let dir = tempfile::tempdir().expect("a directory");
    let id = SessionId::from("fork");
    let events = vec![created(&id, "/work"), user(2, "hello")];

    let records = events.iter().map(LogRecord::Event).collect::<Vec<_>>();
    publish_fork(dir.path(), &rebuild_meta(&id, &events).0, &records).expect("published");

    assert!(dir.path().join(META_FILE).is_file());
    assert_eq!(
        fs::read(dir.path().join(EVENTS_FILE)).expect("the log"),
        jsonl(&events)
    );
}

#[test]
fn a_fork_cancels_only_the_questions_its_source_left_pending() {
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    let open = CommittedPayload::QuestionRequested {
        question_id: servo_agent_plugin_sdk::QuestionId::from("q_1"),
        call_id: CallId::from("call_1"),
        question: "which branch?".to_owned(),
        title: None,
        choices: Vec::new(),
        multiple: false,
        allow_blank: false,
        own_words: false,
        look: servo_agent_plugin_sdk::QuestionLook::default(),
        page: None,
        agent: None,
        steps: Vec::new(),
        later: false,
    };
    let settled = CommittedPayload::QuestionResolved {
        question_id: servo_agent_plugin_sdk::QuestionId::from("q_2"),
        outcome: servo_agent_plugin_sdk::QuestionOutcome::Declined,
        said: None,
    };
    let asked = CommittedPayload::QuestionRequested {
        question_id: servo_agent_plugin_sdk::QuestionId::from("q_2"),
        call_id: CallId::from("call_1"),
        question: "which port?".to_owned(),
        title: None,
        choices: Vec::new(),
        multiple: false,
        allow_blank: false,
        own_words: false,
        look: servo_agent_plugin_sdk::QuestionLook::default(),
        page: None,
        agent: None,
        steps: Vec::new(),
        later: false,
    };
    let extra = [
        Event::committed(11, "2026-12-18T10:00:11.000Z", open),
        Event::committed(12, "2026-12-18T10:00:12.000Z", asked),
        Event::committed(13, "2026-12-18T10:00:13.000Z", settled),
    ];
    append(&dir, &jsonl(&extra));

    let forked = store.fork(&source, None).expect("a fork");
    let events = store.committed(&forked.id).expect("the fork's log");
    let (last, earlier) = events.split_last().expect("records");
    assert!(matches!(
        &earlier.last().expect("a copied record").payload,
        EventPayload::QuestionResolved {
            question_id,
            outcome: servo_agent_plugin_sdk::QuestionOutcome::Declined,said: None, } if question_id.as_str() == "q_2"
    ));
    assert!(matches!(
        &last.payload,
        EventPayload::QuestionResolved {
            question_id,
            outcome: servo_agent_plugin_sdk::QuestionOutcome::Cancelled,said: None, } if question_id.as_str() == "q_1"
    ));
    assert_eq!(last.seq(), Some(14), "the fork numbers its own repair next");
    let source_events = store.committed(&source).expect("the source's log");
    assert_eq!(source_events.len(), 13, "the source stays as it was");
}

/// The log of a session whose second turn read `queue_1`, which had waited for the first,
/// with `queue_2` still waiting behind it.
fn with_a_queue(store: &SessionStore) -> (SessionId, PathBuf) {
    let (id, dir) = leftover(store);
    let picture = serde_json::json!({"type": "image", "media_type": "image/png",
        "blob": blob(&dir, "a picture"), "name": "a.png"});
    let prompt = blob(&dir, "the prompt");
    let mut log = Vec::new();
    for (index, mut record) in [
        serde_json::json!({"type": "session.created", "schema_version": 7,
            "session_id": id, "depth": 0, "cwd": "/work", "model": "m", "provider": "p",
            "api": "chat_completions", "executor": "none", "servo_version": "0.0.0",
            "plugins": [], "system_prompt_sha256": "abc", "system_prompt_blob": prompt}),
        serde_json::json!({"type": "user.message", "msg_id": "msg_1",
            "content": [{"type": "text", "text": "first"}]}),
        serde_json::json!({"type": "turn.started", "turn_id": "turn_2"}),
        serde_json::json!({"type": "message.queued", "queue_id": "queue_1", "text": "second"}),
        serde_json::json!({"type": "message.queued", "queue_id": "queue_2", "text": "third",
            "attachments": [picture]}),
        serde_json::json!({"type": "turn.finished", "turn_id": "turn_2", "reason": "completed"}),
        serde_json::json!({"type": "user.message", "msg_id": "msg_5", "queue_id": "queue_1",
            "content": [{"type": "text", "text": "second"}]}),
        serde_json::json!({"type": "turn.started", "turn_id": "turn_4"}),
        serde_json::json!({"type": "turn.finished", "turn_id": "turn_4", "reason": "completed"}),
    ]
    .into_iter()
    .enumerate()
    {
        record["seq"] = serde_json::json!(index + 1);
        record["ts"] = serde_json::json!("2026-12-18T10:00:00.000Z");
        log.extend(record.to_string().into_bytes());
        log.push(b'\n');
    }
    append(&dir, &log);
    (id, dir)
}

/// The process died between a message and its turn, so the session has nothing else.
#[test]
fn a_session_that_holds_only_a_waiting_message_is_listed_and_opens_with_it() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    let queued = CommittedPayload::MessageQueued {
        keyed: Vec::new(),
        reader: None,
        typed: None,
        queue_id: servo_agent_plugin_sdk::QueueId::new("queue_1"),
        text: "first".to_owned(),
        attachments: Vec::new(),
        expand: Vec::new(),
        excerpts: Vec::new(),
        beside: Vec::new(),
        steering: false,
        front: false,
        from: None,
    };
    let queued = Event::committed(2, "2026-12-18T10:00:00.000Z", queued);
    append(&dir, &jsonl(&[created(&id, "/work"), queued.clone()]));

    let listed = store.list(None).expect("list").entries;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
    assert_eq!(listed[0].updated_at, "2026-12-18T10:00:00.000Z");
    assert_eq!(store.latest_in("/work").expect("it can be resumed").0, id);
    let opened = store.open(&id).expect("it opens");
    assert_eq!(opened.log().events.last(), Some(&queued));
}

/// What a fork's log says after the records it kept from its source.
fn dropped_by_a_fork(store: &SessionStore, source: &SessionId, turn: Option<u32>) -> Vec<String> {
    let forked = store.fork(source, turn).expect("a fork");
    let events = store.committed(&forked.id).expect("the fork's log");
    let written = events[forked.from.seq as usize..].iter();
    let dropped = written.map(|event| match &event.payload {
        EventPayload::MessageWithdrawn {
            queue_id,
            why: servo_agent_plugin_sdk::Withdrawal::Dropped,
        } => queue_id.to_string(),
        other => panic!("only the queue is settled: {other:?}"),
    });
    dropped.collect()
}

/// The message is the source's to send. In the fork it would be sent a second time.
#[test]
fn a_fork_leaves_out_what_waited_in_its_source() {
    let (_home, store) = store();
    let (source, _) = with_a_queue(&store);
    assert_eq!(dropped_by_a_fork(&store, &source, None), ["queue_2"]);
}

/// Both waited then, though one has been read since.
#[test]
fn a_fork_at_an_earlier_turn_leaves_out_what_waited_then() {
    let (_home, store) = store();
    let (source, _) = with_a_queue(&store);
    assert_eq!(
        dropped_by_a_fork(&store, &source, Some(1)),
        ["queue_1", "queue_2"]
    );
}

#[test]
fn a_fork_of_a_session_whose_queue_was_settled_writes_nothing_about_it() {
    let (_home, store) = store();
    let (source, dir) = with_a_queue(&store);
    let taken = CommittedPayload::MessageWithdrawn {
        queue_id: servo_agent_plugin_sdk::QueueId::new("queue_2"),
        why: servo_agent_plugin_sdk::Withdrawal::Taken,
    };
    append(
        &dir,
        &jsonl(&[Event::committed(10, "2026-12-18T10:00:00.000Z", taken)]),
    );
    assert_eq!(
        dropped_by_a_fork(&store, &source, None),
        Vec::<String>::new()
    );
}

#[test]
fn a_fork_cancels_only_the_elicitations_its_source_left_pending() {
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    let open = CommittedPayload::McpElicitationRequested {
        server: "alpha".to_owned(),
        request_id: "1".to_owned(),
        mode: "form".to_owned(),
        message: "Please answer".to_owned(),
    };
    let asked = CommittedPayload::McpElicitationRequested {
        server: "beta".to_owned(),
        request_id: "2".to_owned(),
        mode: "url".to_owned(),
        message: "Sign in".to_owned(),
    };
    let settled = CommittedPayload::McpElicitationResolved {
        server: "beta".to_owned(),
        request_id: "2".to_owned(),
        mode: "url".to_owned(),
        action: "accept".to_owned(),
        source: "user".to_owned(),
        reason: None,
    };
    let extra = [
        Event::committed(11, "2026-12-18T10:00:11.000Z", open),
        Event::committed(12, "2026-12-18T10:00:12.000Z", asked),
        Event::committed(13, "2026-12-18T10:00:13.000Z", settled),
    ];
    append(&dir, &jsonl(&extra));

    let forked = store.fork(&source, None).expect("a fork");
    let events = store.committed(&forked.id).expect("the fork's log");
    let (last, earlier) = events.split_last().expect("records");
    assert!(matches!(
        &earlier.last().expect("a copied record").payload,
        EventPayload::McpElicitationResolved {
            server,
            request_id,
            action,
            source,
            ..
        } if server == "beta"
            && request_id == "2"
            && action == "accept"
            && source == "user"
    ));
    assert!(matches!(
        &last.payload,
        EventPayload::McpElicitationResolved {
            server,
            request_id,
            mode,
            action,
            source,
            reason,
        } if server == "alpha"
            && request_id == "1"
            && mode == "form"
            && action == "cancel"
            && source == "cancel"
            && reason.as_deref() == Some("cancelled")
    ));
    assert_eq!(last.seq(), Some(14), "the fork numbers its own repair next");
    let source_events = store.committed(&source).expect("the source's log");
    assert_eq!(source_events.len(), 13, "the source stays as it was");
}

#[test]
fn a_fork_copies_the_log_up_to_a_turn_and_leaves_the_source_alone() {
    let (_home, store) = store();
    let (source, from_dir) = forkable(&store);
    let before = fs::read(from_dir.join(EVENTS_FILE)).expect("the source log");

    let forked = store.fork(&source, Some(1)).expect("a fork");
    assert_eq!(
        fs::read(from_dir.join(EVENTS_FILE)).expect("the source log"),
        before,
        "the source's log is not written"
    );
    assert_eq!(forked.reason, TurnReason::Completed);
    assert_eq!(
        forked.from,
        ForkedFrom::new(source.clone(), 1, 6),
        "the model change after turn 1 is kept, the second question is not"
    );

    let dir = store.dir(&forked.id).expect("the fork's directory");
    let source_events = store.committed(&source).expect("the source");
    let events = store.committed(&forked.id).expect("the fork");
    assert_eq!(events.len(), 6);
    match &events[0].payload {
        EventPayload::SessionCreated {
            session_id,
            forked_from,
            parent_id,
            depth,
            ..
        } => {
            assert_eq!(session_id, &forked.id);
            assert_eq!(forked_from.as_ref(), Some(&forked.from));
            assert_eq!((parent_id, *depth), (&None, 0));
        }
        other => panic!("the fork starts with {other:?}"),
    }
    assert_eq!(events[0].seq(), source_events[0].seq());
    assert_eq!(events[0].ts(), source_events[0].ts());
    let spill = dir.join(OUTPUTS_DIR).join("call_1.txt");
    for (copy, original) in events.iter().zip(&source_events).skip(1) {
        match (&copy.payload, &original.payload) {
            (
                EventPayload::ToolFinished {
                    outcome:
                        servo_agent_plugin_sdk::protocol::ExecOutcome {
                            output_path: Some(copied),
                            ..
                        },
                    ..
                },
                EventPayload::ToolFinished { .. },
            ) => assert_eq!(copied, &spill.display().to_string()),
            _ => assert_eq!(copy, original, "kept as it was"),
        }
    }
    assert_eq!(
        fs::read_to_string(&spill).expect("the spill"),
        "full output"
    );
    let prompt = events[0].payload.clone();
    let EventPayload::SessionCreated {
        system_prompt_blob, ..
    } = prompt
    else {
        unreachable!()
    };
    assert_eq!(
        read_blob_in(&dir, &system_prompt_blob).expect("the prompt blob"),
        b"the prompt"
    );
    assert!(
        !dir.join(BLOBS_DIR)
            .join(sha256_hex(b"the reply").as_str())
            .exists(),
        "a blob only a later turn cites is not copied"
    );
    for file in [
        dir.join(BLOBS_DIR).join(sha256_hex(b"the prompt").as_str()),
        spill,
    ] {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(&file).expect("a copy").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{}", file.display());
    }
    assert!(!dir.join(format!("{EVENTS_FILE}.tmp")).exists());
}

/// A source whose person ran a command between two turns: the first turn's
/// fork keeps that command's records, and its saved output is a file the
/// result names.
fn forkable_with_a_persons_command(store: &SessionStore) -> (SessionId, PathBuf, PathBuf) {
    let (id, dir) = leftover(store);
    let prompt = blob(&dir, "the prompt");
    fs::create_dir_all(dir.join(OUTPUTS_DIR)).expect("outputs");
    let spill = dir.join(OUTPUTS_DIR).join("bash-1.txt");
    fs::write(&spill, "everything the command printed").expect("a spill");
    let records = [
        serde_json::json!({"type": "session.created", "schema_version": 1,
                "session_id": id, "depth": 0, "cwd": "/work", "model": "m", "provider": "p",
                "api": "chat_completions", "executor": "none", "servo_version": "0.0.0",
                "plugins": [], "system_prompt_sha256": "abc", "system_prompt_blob": prompt}),
        serde_json::json!({"type": "user.message", "msg_id": "msg_1",
                "content": [{"type": "text", "text": "first"}]}),
        serde_json::json!({"type": "turn.started", "turn_id": "turn_2"}),
        serde_json::json!({"type": "turn.finished", "turn_id": "turn_2", "reason": "completed"}),
        serde_json::json!({"type": "shell.started", "shell_id": "shell_3",
                "command": "make", "timeout_s": 120}),
        serde_json::json!({"type": "shell.finished", "shell_id": "shell_3", "msg_id": "msg_4",
                "command": "make", "exit_code": 0, "timed_out": false, "interrupted": false,
                "duration_ms": 1, "output_inline": "cut; full output: $SESSION/outputs/bash-1.txt",
                "output_path": spill.display().to_string(), "output_bytes": 30,
                "output_lines": 1, "binary": false}),
        serde_json::json!({"type": "user.message", "msg_id": "msg_5",
                "content": [{"type": "text", "text": "second"}]}),
    ];
    let events: Vec<Event> = records
        .into_iter()
        .enumerate()
        .map(|(index, mut record)| {
            record["seq"] = serde_json::json!(index + 1);
            record["ts"] = serde_json::json!(format!("2026-12-18T10:00:{index:02}.000Z"));
            serde_json::from_value(record).expect("a record")
        })
        .collect();
    append(&dir, &jsonl(&events));
    (id, dir, spill)
}

/// The command's records go with the turn they follow, and so does the file its
/// result tells the model to read: the fork holds its own copy and the record
/// names it, or the fork's model would be sent to a file that is not there.
#[test]
fn a_fork_copies_the_saved_output_of_a_persons_command() {
    let (_home, store) = store();
    let (source, _dir, _spill) = forkable_with_a_persons_command(&store);

    let forked = store.fork(&source, Some(1)).expect("a fork");
    let events = store.committed(&forked.id).expect("the fork");
    let copy = store
        .dir(&forked.id)
        .expect("the fork's directory")
        .join(OUTPUTS_DIR)
        .join("bash-1.txt");
    assert_eq!(events.len(), 6, "the command's two records are kept");
    assert!(
        matches!(
                        &events[5].payload,
                        EventPayload::ShellFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome {
            output_path: Some(path),
            ..
        },
            ..
        }
                            if path == &copy.display().to_string()
                    ),
        "the record names the fork's copy: {:?}",
        events[5]
    );
    assert_eq!(
        fs::read_to_string(&copy).expect("the copy"),
        "everything the command printed"
    );
}

/// What Servo's own requests said goes along, and one whose text was not kept is no reason to
/// refuse the fork.
#[test]
fn a_fork_copies_what_servos_own_requests_said() {
    let (_home, store) = store();
    let (source, from_dir) = forkable(&store);
    let log = from_dir.join(EVENTS_FILE);
    let text = fs::read_to_string(&log).expect("the source log");
    // Two of its records become such requests, which keeps the numbers as they are.
    let mut made = 0;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let mut event: serde_json::Value = serde_json::from_str(line).expect("JSON");
            if made < 2 && event["type"] == "model.changed" {
                made += 1;
                event = serde_json::json!({"v": event["v"], "seq": event["seq"], "ts": event["ts"],
                    "type": "model.side_request", "req_id": format!("side_{made}"),
                    "purpose": "title", "provider": "p", "model": "m", "finish_reason": "stop",
                    "usage": {"input_tokens": 1, "output_tokens": 1}, "latency_ms": 1});
            }
            event.to_string()
        })
        .collect();
    assert!(made > 0, "{text}");
    fs::write(&log, lines.join("\n") + "\n").expect("the new log");
    let plain = store.fork(&source, Some(1)).expect("a fork without it");
    let requests = |id: &SessionId| store.dir(id).expect("a folder").join("requests");
    assert!(!requests(&plain.id).exists());

    fs::create_dir(from_dir.join("requests")).expect("a folder");
    fs::write(from_dir.join("requests/side_1.json"), "{}").expect("written");
    fs::write(from_dir.join("requests/side_9.json"), "{}").expect("one of a later turn");
    let forked = store.fork(&source, Some(1)).expect("a fork");
    let copied = fs::read_dir(requests(&forked.id)).expect("the copies");
    let copied: Vec<_> = copied.map(|file| file.unwrap().file_name()).collect();
    assert_eq!(copied, ["side_1.json"]);
}

/// A source that lost the file its result cites cannot be copied whole, for a
/// person's command as for a model's.
#[test]
fn a_fork_is_refused_when_a_persons_command_lost_its_saved_output() {
    let (_home, store) = store();
    let (source, _dir, spill) = forkable_with_a_persons_command(&store);
    fs::remove_file(&spill).expect("lose the spill");
    assert!(matches!(
        store.fork(&source, Some(1)),
        Err(StoreError::Fork {
            refusal: ForkRefusal::Missing { .. },
            ..
        })
    ));
}

/// However often a conversation is forked, each copy can say where it began.
#[test]
fn a_fork_of_a_fork_names_the_session_that_the_conversation_began_in() {
    let (_home, store) = store();
    let (source, _) = forkable(&store);
    let fork = store.fork(&source, None).expect("a fork");
    let second = store.fork(&fork.id, None).expect("a fork of it");
    let third = store.fork(&second.id, None).expect("a fork of that");
    assert_eq!(fork.from.first, None);
    for of in [&fork, &second, &third] {
        assert_eq!(of.from.began_in(), &source);
    }
    assert_eq!(third.from.session_id, second.id);
}

#[test]
fn a_fork_is_listed_with_its_lineage_and_opens_on_its_own() {
    let (_home, store) = store();
    let (source, _) = forkable(&store);
    let forked = store.fork(&source, None).expect("a fork");
    assert_eq!(forked.from.turn, 2);

    let meta = read_meta(&store.dir(&forked.id).expect("dir")).expect("the index");
    assert_eq!(meta.forked_from.as_ref(), Some(&forked.from));
    assert_eq!(meta.title.as_deref(), Some("first"));
    assert_eq!(meta.model, "other");
    assert_eq!(meta.status, SessionStatus::Idle);

    let open = store.open(&forked.id).expect("the fork opens");
    assert_eq!(open.meta().forked_from.as_ref(), Some(&forked.from));
    drop(open);
    fs::remove_file(store.dir(&forked.id).expect("dir").join(META_FILE)).expect("drop meta");
    let rebuilt = store.open(&forked.id).expect("the fork opens");
    assert_eq!(
        rebuilt.meta().forked_from.as_ref(),
        Some(&forked.from),
        "the lineage is rebuilt from the fork's own log"
    );
    let listed = store.list(None).expect("a listing");
    assert_eq!(listed.entries.len(), 2);
}

#[test]
fn a_running_source_is_forked_without_waiting_for_its_lock() {
    let (_home, store) = store();
    let (source, _) = forkable(&store);
    let held = store.open(&source).expect("the source is open elsewhere");
    let forked = store.fork(&source, None).expect("forked while locked");
    let open = store.open(&forked.id).expect("the fork takes its own lock");
    assert!(matches!(
        store.open(&source),
        Err(StoreError::SessionLocked { .. })
    ));
    drop((held, open));
}

#[test]
fn a_fork_of_a_fork_names_its_own_source() {
    let (_home, store) = store();
    let (source, _) = forkable(&store);
    let first = store.fork(&source, None).expect("a fork");
    let second = store.fork(&first.id, Some(1)).expect("a fork of the fork");
    assert_eq!(second.from.session_id, first.id);
    let events = store.committed(&second.id).expect("the second fork");
    let spill = store
        .dir(&second.id)
        .expect("dir")
        .join(OUTPUTS_DIR)
        .join("call_1.txt");
    assert!(events.iter().any(|event| matches!(
                &event.payload,
                EventPayload::ToolFinished {
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome {
        output_path: Some(path),
        ..
    },
        ..
    }
                    if path == &spill.display().to_string()
            )));
}

#[test]
fn a_child_is_not_forked() {
    let (_home, store) = store();
    let (parent, _) = forkable(&store);
    let (child, dir) = leftover(&store);
    append(
        &dir,
        &jsonl(&[spawned(&child, "/work", Some(&parent), 1), user(2, "task")]),
    );
    assert!(matches!(
        store.fork(&child, None),
        Err(StoreError::Fork {
            refusal: ForkRefusal::Child,
            ..
        })
    ));
    assert_eq!(store.list(None).expect("a listing").entries.len(), 2);
}

#[test]
fn a_source_missing_a_cited_file_makes_no_fork() {
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    fs::remove_file(dir.join(OUTPUTS_DIR).join("call_1.txt")).expect("lose the spill");
    match store.fork(&source, None) {
        Err(
            error @ StoreError::Fork {
                refusal: ForkRefusal::Missing { .. },
                ..
            },
        ) => assert!(
            error.to_string().contains("call_1.txt is missing"),
            "{error}"
        ),
        other => panic!("expected a refusal, got {other:?}"),
    }
    let sessions = fs::read_dir(store.root()).expect("the store").count();
    assert_eq!(sessions, 1, "no directory was made for the fork");
}

#[test]
fn sources_that_cannot_be_forked_are_refused() {
    let (_home, store) = store();
    assert!(matches!(
        store.fork(&SessionId::from("01NOPE"), None),
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        store.fork(&SessionId::from("../x"), None),
        Err(StoreError::InvalidId(_))
    ));
    let (never, _) = leftover(&store);
    assert!(matches!(
        store.fork(&never, None),
        Err(StoreError::NotInitialized(_))
    ));
    let (corrupt, dir) = leftover(&store);
    append(&dir, b"{not json}\n");
    assert!(matches!(
        store.fork(&corrupt, None),
        Err(StoreError::Corrupt { .. })
    ));
    let (idle, dir) = leftover(&store);
    append(&dir, &jsonl(&[created(&idle, "/work"), user(2, "hi")]));
    match store.fork(&idle, None) {
        Err(
            error @ StoreError::Fork {
                refusal: ForkRefusal::NoFinishedTurn,
                ..
            },
        ) => assert_eq!(
            error.to_string(),
            format!("cannot fork {idle}: it has no finished turn to fork")
        ),
        other => panic!("expected a refusal, got {other:?}"),
    }
    let (bad_blob, dir) = forkable(&store);
    let mut events = store.committed(&bad_blob).expect("a log");
    if let EventPayload::SessionCreated {
        system_prompt_blob, ..
    } = &mut events[0].payload
    {
        *system_prompt_blob = BlobRef::new("sha256:../../x");
    }
    fs::write(dir.join(EVENTS_FILE), jsonl(&events)).expect("rewrite");
    assert!(matches!(
        store.fork(&bad_blob, None),
        Err(StoreError::InvalidBlob(_))
    ));
}

#[test]
fn a_symlink_in_place_of_a_cited_file_is_missing() {
    let (home, store) = store();
    let (source, dir) = forkable(&store);
    let spill = dir.join(OUTPUTS_DIR).join("call_1.txt");
    fs::remove_file(&spill).expect("remove");
    let outside = home.path().join("outside.txt");
    fs::write(&outside, "elsewhere").expect("outside");
    std::os::unix::fs::symlink(&outside, &spill).expect("a symlink");
    assert!(
        matches!(
            store.fork(&source, None),
            Err(StoreError::Fork {
                refusal: ForkRefusal::Missing { .. },
                ..
            })
        ),
        "a symlink is not a file the source saved"
    );
    assert_eq!(fs::read_dir(store.root()).expect("the store").count(), 1);
}

#[test]
fn a_copy_that_fails_takes_the_new_directory_with_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    // A file that is there but cannot be read fails the copy, which comes
    // after the fork's directory is made.
    let spill = dir.join(OUTPUTS_DIR).join("call_1.txt");
    fs::set_permissions(&spill, fs::Permissions::from_mode(0o000)).expect("chmod");
    let result = store.fork(&source, None);
    fs::set_permissions(&spill, fs::Permissions::from_mode(0o600)).expect("chmod back");
    assert!(matches!(result, Err(StoreError::Io { .. })), "{result:?}");
    assert_eq!(
        fs::read_dir(store.root()).expect("the store").count(),
        1,
        "the half-made fork is gone"
    );
}

#[test]
fn a_fork_gets_a_copy_of_what_the_model_kept_when_it_is_small() {
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    fs::create_dir_all(dir.join("scratch")).expect("a folder");
    fs::write(dir.join("scratch/notes.md"), "notes").expect("notes");
    fs::create_dir_all(dir.join("plan/1")).expect("a plan");
    fs::write(dir.join("plan/1/big.sql"), vec![b'x'; 2 * 1024 * 1024]).expect("a large file");

    let fork = store.fork(&source, None).expect("a fork").id;

    let copy = store.dir(&fork).expect("its folder");
    let read = |file: &str| fs::read_to_string(copy.join(file)).expect("a file");
    assert_eq!(read("scratch/notes.md"), "notes");
    let note = read("plan/NOT-COPIED.txt");
    assert!(note.contains("too large to copy"), "{note}");
    assert!(note.contains(&dir.join("plan").display().to_string()));
    let plan = fs::read_dir(copy.join("plan/1")).expect("its number is taken");
    assert_eq!(plan.count(), 0);

    let agent = store.fork_below(&source, 1).expect("an agent").id;
    let own = store.dir(&agent).expect("its folder").join("scratch");
    assert_eq!(fs::read_dir(own).expect("its own").count(), 0);
}

/// It takes no space, and its copy would.
#[test]
fn a_fork_leaves_a_sparse_file_behind() {
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    fs::create_dir_all(dir.join("scratch/deep")).expect("a folder");
    let file = File::create(dir.join("scratch/deep/image")).expect("a file");
    file.set_len(1 << 40).expect("a sparse file");

    let fork = store.fork(&source, None).expect("a fork").id;

    let copy = store.dir(&fork).expect("its folder").join("scratch");
    assert!(copy.join("NOT-COPIED.txt").exists());
    assert!(!copy.join("deep").exists());
}

#[test]
fn only_a_path_into_the_sources_own_outputs_is_a_spill() {
    let id = SessionId::from("01S");
    assert_eq!(
        spill_file("/h/sessions/01S/outputs/bash-1.txt", &id),
        Some("bash-1.txt")
    );
    assert_eq!(
        spill_file("/other/01S/outputs/bash-1.txt", &id),
        Some("bash-1.txt")
    );
    assert_eq!(spill_file("/h/sessions/01T/outputs/bash-1.txt", &id), None);
    assert_eq!(spill_file("/h/sessions/01S/blobs/bash-1.txt", &id), None);
    assert_eq!(spill_file("bash-1.txt", &id), None);
    assert_eq!(spill_file("/", &id), None);
}

use proptest::prelude::*;
use servo_agent_plugin_sdk::{
    BlobRef as TestBlob, CallId as TestCallId, FinishReason, ToolCall, TurnId, TurnReason, Usage,
};

fn property_events(id: &SessionId, masks: &[(u8, u8)]) -> Vec<Event> {
    let mut events = vec![created(id, "/work")];
    let mut seq = 2u64;
    events.push(Event::committed(
        seq,
        "2026-12-09T10:00:01.000Z",
        CommittedPayload::TurnStarted {
            turn_id: TurnId::from("turn_1"),
        },
    ));
    seq += 1;
    for (batch, (call_mask, answer_mask)) in masks.iter().enumerate() {
        let names: Vec<String> = (0..3)
            .filter(|bit| call_mask & (1 << bit) != 0)
            .map(|bit| format!("call_{bit}"))
            .collect();
        let calls: Vec<ToolCall> = names
            .iter()
            .map(|name| {
                ToolCall::new(
                    TestCallId::from(name.clone()),
                    "bash".to_owned(),
                    r#"{"command":"ls","description":"list"}"#.to_owned(),
                )
            })
            .collect();
        events.push(Event::committed(
            seq,
            "2026-12-09T10:00:01.000Z",
            CommittedPayload::ModelResponse {
                req_id: servo_agent_plugin_sdk::ReqId::from(format!("req_{batch}")),
                msg_id: MsgId::from(format!("msg_{batch}")),
                blocks: {
                    let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
                    if let Some(reasoning) = None::<String>
                        && !reasoning.is_empty()
                    {
                        blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                            reasoning, None,
                        ));
                    }
                    let text = String::new();
                    if !text.is_empty() {
                        blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
                    }
                    blocks.extend(
                        (calls)
                            .into_iter()
                            .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
                    );
                    blocks
                },
                finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                usage: Usage::default(),
                latency_ms: 5,
                thought_ms: None,
                reply_blob: Some(TestBlob::new("sha256:raw")),
                reply_sha256: None,
                interrupted: false,
                reasoning_details: None,
                reasoning_field: None,
                served: None,
            },
        ));
        seq += 1;
        for (bit, name) in names.iter().enumerate() {
            if answer_mask & (1 << bit) == 0 {
                continue;
            }
            events.push(Event::committed(
                seq,
                "2026-12-09T10:00:01.000Z",
                CommittedPayload::ToolFinished {
                    call_id: TestCallId::from(name.clone()),
                    shell_reset: false,
                    shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
                    cwd: None,
                    outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(3, "a".to_owned())
                        .with_exit_code(Some(0))
                        .with_signal(None)
                        .with_timed_out(false)
                        .with_interrupted(false)
                        .with_output_path(None)
                        .with_output_bytes(1)
                        .with_output_lines(1)
                        .with_binary(false),
                    parts: Vec::new(),
                    annotations: Vec::new(),
                },
            ));
            seq += 1;
        }
    }
    let _ = seq;
    events
}

fn assert_fold_pairs(events: Vec<Event>) {
    let snapshot = crate::fold::fold(events);
    let mut calls = std::collections::BTreeMap::<String, usize>::new();
    let mut results = std::collections::BTreeMap::<String, usize>::new();
    for message in snapshot.messages {
        match message {
            servo_agent_plugin_sdk::Message::Assistant { blocks, .. } => {
                for block in blocks {
                    if let servo_agent_plugin_sdk::AssistantBlock::ToolCall(call) = block {
                        *calls.entry(call.call_id.as_str().to_owned()).or_default() += 1;
                    }
                }
            }
            servo_agent_plugin_sdk::Message::Tool { tool_call_id, .. } => {
                *results.entry(tool_call_id.as_str().to_owned()).or_default() += 1;
            }
            _ => {}
        }
    }
    assert_eq!(results, calls, "one result per call");
}

fn repaired_events(mut events: Vec<Event>) -> Vec<Event> {
    let recovery = crate::recover::recovery(&events);
    for payload in recovery.repair {
        let seq = events.len() as u64 + 1;
        events.push(Event::committed(seq, "2026-12-09T10:00:01.000Z", payload));
    }
    events
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]

    /// Cutting the log at every byte never yields a partial event. Complete
    /// lines survive, the torn tail is counted, and recovery over the complete
    /// prefix pairs every assistant call with exactly one result.
    #[test]
    fn a_log_cut_at_any_byte_recovers_every_complete_event(
        masks in prop::collection::vec((any::<u8>(), any::<u8>()), 1..=2),
    ) {
        let id = SessionId::from("01ARZ3NDEKTSV4RRFFQ69G5FAV");
        let events = property_events(&id, &masks);
        let mut log = Vec::new();
        for event in &events {
            log.extend_from_slice(serde_json::to_string(event).unwrap().as_bytes());
            log.push(b'\n');
        }
        for cut in 0..=log.len() {
            let read = parse_log(Path::new("events.jsonl"), &log[..cut], false)
                .expect("cut prefix is valid");
            let complete = log[..cut].iter().filter(|byte| **byte == b'\n').count();
            assert_eq!(read.events.len(), complete, "cut {cut}");
            assert_eq!(read.dropped, (cut - read.good as usize) as u64, "cut {cut}");
            if is_initialized(&read.events) {
                assert_fold_pairs(repaired_events(read.events));
            }
        }
    }

    /// A torn tail found on disk is truncated to the last complete line and
    /// reported once; the repaired log then opens cleanly.
    #[test]
    fn opening_a_torn_log_repairs_its_tail(
        masks in prop::collection::vec((any::<u8>(), any::<u8>()), 1..=2),
        cut_raw in any::<usize>(),
    ) {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        let events = property_events(&id, &masks);
        let mut log = Vec::new();
        for event in &events {
            log.extend_from_slice(serde_json::to_string(event).unwrap().as_bytes());
            log.push(b'\n');
        }
        let at = cut_raw % (log.len() + 1);
        append(&dir, &log[..at]);
        let complete = log[..at].iter().filter(|byte| **byte == b'\n').count();
        let good: usize = log[..at]
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |last| last + 1);
        let read = store.committed(&id).expect("committed read");
        assert_eq!(read.len(), complete);
        assert_eq!(fs::read(dir.join(EVENTS_FILE)).unwrap(), &log[..at], "read does not repair");
        if complete == 0 {
            assert!(matches!(store.open(&id), Err(StoreError::NotInitialized(_))));
        } else {
            let open = store.open(&id).expect("initialized log opens");
            assert_eq!(open.events().len(), complete);
            assert_eq!(open.dropped_bytes(), (at - good) as u64);
            drop(open);
            assert_eq!(fs::read(dir.join(EVENTS_FILE)).unwrap(), &log[..good]);
            assert_fold_pairs(repaired_events(store.committed(&id).unwrap()));
        }
    }

    /// Arbitrary bytes never panic the parser, and reported offsets stay in bounds.
    #[test]
    fn parsing_arbitrary_log_bytes_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..256)) {
        if let Ok(read) = parse_log(Path::new("events.jsonl"), bytes.as_slice(), false) {
            prop_assert!(read.good <= bytes.len() as u64);
            prop_assert_eq!(read.dropped, (bytes.len() as u64) - read.good);
            prop_assert!(read.lines.is_empty());
        }
    }
}

/// A resume moves the history out to its one owner rather than copying it, and
/// the handle it came from goes on holding none.
#[test]
fn a_taken_log_is_not_kept_and_what_is_written_follows_it() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(&dir, &jsonl(&[created(&id, "/work"), user(2, "hello")]));

    let mut open = store.open(&id).expect("open");
    let log = open.take_log();
    assert_eq!(log.events.len(), 2);
    assert!(open.events().is_empty());

    // The next record follows the last one of the log all the same.
    let title = CommittedPayload::SessionRenamed {
        title: "after it".to_owned(),
        generated: false,
    };
    store.record(open, title).expect("written");
    let reopened = store.open(&id).expect("the log is whole");
    assert_eq!(reopened.events().len(), 3);
}

/// What a session says of itself without its index comes from its log.
#[test]
fn a_locked_session_without_an_index_is_described_by_its_log() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(&dir, &jsonl(&[created(&id, "/work"), user(2, "hello")]));
    let _ = fs::remove_file(dir.join(META_FILE));

    let locked = store.lock_only(&id).expect("the lock");

    assert_eq!(locked.meta().expect("its log tells").cwd, "/work");
    assert!(!dir.join(META_FILE).exists(), "only an open writes it");
}

/// Whoever starts many sessions looks at the first line of each log, and something else may be
/// in the place of one.
#[test]
fn only_a_file_is_read_for_what_began_a_session() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    let log = dir.join(EVENTS_FILE);
    let _ = fs::remove_file(&log);
    nix::unistd::mkfifo(&log, nix::sys::stat::Mode::S_IRWXU).expect("a pipe");
    assert_eq!(store.begun_by(&id), (None, None));

    fs::remove_file(&log).expect("removed");
    std::os::unix::fs::symlink("/dev/zero", &log).expect("a link");
    assert_eq!(store.begun_by(&id), (None, None));
}

/// A probe of the lock has it for a moment, which is no reason to say that somebody works in
/// the session.
#[test]
fn a_lock_that_is_only_looked_at_is_not_held() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    drop(store.lock_only(&id).expect("it is free"));
    let file = File::open(dir.join(LOCK_FILE)).expect("the lock file");
    let probe = Flock::lock(file, FlockArg::LockSharedNonblock).expect("a probe");
    let looked = thread::spawn(move || {
        thread::sleep(Duration::from_micros(200));
        drop(probe);
    });
    store.lock_now(&id).expect("the probe is over");
    looked.join().expect("it ended");
}

/// The index of `session` says that it was used at `ts`, whatever its log says.
fn dated_by_index(session: &OpenSession, ts: &str) {
    let mut meta = session.meta();
    ts.clone_into(&mut meta.updated_at);
    write_meta(session.dir(), &meta, Sync::Full).expect("a stale index");
}

/// Lines longer than any read buffer still come back whole, and only the tail
/// with no newline is counted as lost.
#[test]
fn a_log_of_long_lines_drops_only_its_torn_tail() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    let long = "x".repeat(100_000);
    let good = jsonl(&[created(&id, "/work"), user(2, &long), user(3, &long)]);
    let torn = format!("{{\"seq\":4,\"type\":\"{long}");
    append(&dir, &good);
    append(&dir, torn.as_bytes());

    let open = store.open(&id).expect("open");

    assert_eq!(open.events().len(), 3);
    assert_eq!(open.dropped_bytes(), torn.len() as u64);
    assert_eq!(
        fs::metadata(dir.join(EVENTS_FILE)).expect("log").len(),
        good.len() as u64
    );
}

/// Make every sync of the session fail: the index cannot replace a directory.
fn unsyncable(dir: &std::path::Path) {
    let meta = dir.join(META_FILE);
    fs::remove_file(&meta).expect("remove the cache");
    fs::create_dir(&meta).expect("a directory where the index goes");
}

/// The sidecar is the only other copy of the count, so it may not go while the
/// record that took the count over could still be lost to a power cut.
#[test]
fn a_dropped_count_is_kept_while_the_resume_record_cannot_be_synced() {
    let (_home, store) = store();
    let (id, dir) = leftover(&store);
    append(&dir, &jsonl(&[created(&id, "/work")]));
    append(&dir, br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","ty"#);
    let open = Arc::new(store.open(&id).expect("open"));
    assert!(dir.join(DROPPED_FILE).exists());
    unsyncable(&dir);

    open.sink(Arc::new(DiscardEvents))
        .write(Event::committed(
            2,
            "2026-12-09T10:00:02.000Z",
            CommittedPayload::SessionResumed {
                system_prompt_layout: None,
                schema_version: servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION,
                recovered_events: 1,
                dropped_bytes: open.dropped_bytes(),
                servo_version: "0.0.0".to_owned(),
                system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("abc"),
                system_prompt_blob: BlobRef::new("sha256:abc"),
                model: None,
                provider: None,
                reasoning_effort: None,
                executor: None,
            },
        ))
        .expect("the record is appended");

    assert!(dir.join(DROPPED_FILE).exists(), "the count was not let go");
}

#[test]
fn reaped_outcomes_are_kept_until_the_log_that_records_them_is_synced() {
    let (_home, store) = store();
    let open = store.create(new_session("/work")).expect("create");
    let reaped = vec![(Reaped::Stopped { pid: 7 }, None)];
    open.remember_reaped(&reaped).expect("remember");
    let meta = open.dir().join(META_FILE);
    let cached = fs::read(&meta).ok();
    fs::remove_file(&meta).ok();
    fs::create_dir(&meta).expect("a directory where the index goes");

    open.forget_reaped();

    assert_eq!(open.pending_reaped().expect("kept"), reaped);

    fs::remove_dir(&meta).expect("the store can sync again");
    if let Some(cached) = cached {
        fs::write(&meta, cached).expect("restore the cache");
    }
    open.forget_reaped();
    assert!(open.pending_reaped().expect("forgotten").is_empty());
}

/// A log whose last turn is followed by a choice of `manual` and an answer.
fn permitted(store: &SessionStore) -> SessionId {
    let (id, dir) = forkable(store);
    let last = store.committed(&id).expect("the log").len() as u64;
    let at =
        |offset: u64, payload| Event::committed(last + offset, "2026-12-09T10:00:09.000Z", payload);
    append(
        &dir,
        &jsonl(&[
            at(
                1,
                CommittedPayload::PermissionModeChanged {
                    mode: servo_agent_plugin_sdk::PermissionMode::Manual,
                },
            ),
            at(
                2,
                CommittedPayload::PermissionRemembered {
                    kind: servo_agent_plugin_sdk::PermissionKind::Command,
                    pattern: "git push".to_owned(),
                    access: None,
                },
            ),
        ]),
    );
    id
}

#[test]
fn a_fork_cut_before_a_stricter_mode_still_starts_in_it() {
    let (_home, store) = store();
    let source = permitted(&store);

    let forked = store.fork(&source, Some(1)).expect("a fork");

    let events = store.committed(&forked.id).expect("its log");
    let modes: Vec<_> = events
        .iter()
        .filter_map(|event| match event.payload {
            EventPayload::PermissionModeChanged { mode } => Some(mode),
            _ => None,
        })
        .collect();
    assert_eq!(modes, [servo_agent_plugin_sdk::PermissionMode::Manual]);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.payload, EventPayload::PermissionRemembered { .. })),
        "an answer given after the cut is not in it"
    );
    let seqs: Vec<u64> = events.iter().filter_map(Event::seq).collect();
    let mut sorted = seqs.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(seqs, sorted, "the added record follows the copied ones");
}

/// A job's question that is still open belongs to the session it was asked in.
#[test]
fn a_fork_settles_a_question_its_source_is_still_waiting_on() {
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    let events = store.committed(&source).expect("the log");
    let asked = CommittedPayload::PermissionRequested {
        permission_id: servo_agent_plugin_sdk::PermissionId::from("perm_99"),
        call_id: None,
        line: "git push".to_owned(),
        items: Vec::new(),
        unreadable: None,
        rerun: false,
        agent: None,
        shell: None,
        view: None,
    };
    // Before the last turn's end, so a cut there copies it.
    let end = events
        .iter()
        .rposition(|event| matches!(event.payload, EventPayload::TurnFinished { .. }))
        .expect("a finished turn");
    let mut lines: Vec<Event> = events[..end].to_vec();
    lines.push(Event::committed(0, "2026-12-09T10:00:09.000Z", asked));
    lines.extend_from_slice(&events[end..]);
    let mut log = String::new();
    for (index, event) in lines.iter().enumerate() {
        let mut line = serde_json::to_value(event).expect("encode");
        line["seq"] = serde_json::json!(index + 1);
        log.push_str(&format!("{line}\n"));
    }
    fs::write(dir.join(EVENTS_FILE), log).expect("the log");

    let forked = store.fork(&source, None).expect("a fork");

    let settled: Vec<_> = store
        .committed(&forked.id)
        .expect("its log")
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::PermissionResolved {
                permission_id,
                answer,
                ..
            } => Some((permission_id.to_string(), answer)),
            _ => None,
        })
        .collect();
    assert_eq!(
        settled,
        [(
            "perm_99".to_owned(),
            servo_agent_plugin_sdk::PermissionDecision::Deny
        )]
    );
}

#[test]
fn a_moved_session_is_listed_in_its_new_folder_and_dated_as_before() {
    let (_home, store) = store();
    let (id, _dir) = forkable(&store);
    let open = store.open(&id).expect("open");
    let before = open.meta();

    let from = store.record_move(open, "/elsewhere").expect("moved");

    assert_eq!(from, "/work");
    let after = store.open(&id).expect("open").meta();
    assert_eq!(after.cwd, "/elsewhere");
    assert_eq!(
        after.updated_at, before.updated_at,
        "a move is not activity"
    );
    let open = store.open(&id).expect("open");
    let again = store.record_move(open, "/third").expect("moved again");
    assert_eq!(again, "/elsewhere");
}

/// What was taken from a fork is a record like a move: it ends the log and dates nothing.
#[test]
fn a_take_does_not_date_a_session() {
    let (_home, store) = store();
    let (id, _dir) = forkable(&store);
    let open = store.open(&id).expect("open");
    let before = open.meta();
    let taken = CommittedPayload::ForkTaken {
        snapshot: "abc".to_owned(),
        to: "/work".to_owned(),
        files: vec!["a".to_owned()],
    };
    store.record(open, taken).expect("recorded");
    let open = store.open(&id).expect("open");
    assert_eq!(open.meta().updated_at, before.updated_at);
    let last = open.events().last().expect("a record");
    assert!(matches!(last.payload, EventPayload::ForkTaken { .. }));
}

#[test]
fn turns_are_held_by_one_at_a_time() {
    let (_home, store) = store();
    let (id, _dir) = forkable(&store);
    let held = store.hold_turns(&id).expect("a session");
    assert!(held.is_some());
    assert!(store.hold_turns(&id).expect("a session").is_none());
    assert!(store.open(&id).is_ok(), "the session itself is free");
    drop(held);
    assert!(store.hold_turns(&id).expect("a session").is_some());
    let gone = store.hold_turns(&SessionId::from("20261218-100000-ffff"));
    assert!(matches!(gone, Err(StoreError::NotFound(_))));
}

#[test]
fn a_fork_works_in_the_folder_its_source_has_now() {
    let (_home, store) = store();
    let (id, _dir) = forkable(&store);
    let unmoved = store.fork(&id, None).expect("a fork");
    let open = store.open(&id).expect("open");
    store.record_move(open, "/elsewhere").expect("moved");

    let forked = store.fork(&id, Some(1)).expect("a fork before the move");

    assert_eq!(
        store.open(&forked.id).expect("open the fork").meta().cwd,
        "/elsewhere"
    );
    assert_eq!(store.open(&unmoved.id).expect("open").meta().cwd, "/work");
}

/// What is recorded about where a fork was put is what it is told by, and its model hears
/// of the folder only when that is another.
#[test]
fn a_fork_is_put_where_its_caller_says() {
    let (_home, store) = store();
    let (id, _dir) = forkable(&store);
    let own = ForkWorkspace::own("/work", "/trees/otter", "otter", "abc", ForkedFiles::Now);
    let mut given = None;
    let forked = store
        .fork_placed::<StoreError>(&id, Some(1), |fork, point| {
            given = Some((fork.clone(), point.clone()));
            Ok(Some(ForkPlace {
                cwd: "/trees/otter/sub".to_owned(),
                workspace: own.clone(),
            }))
        })
        .expect("a fork");
    let point = store.fork_point(&id, Some(1)).expect("a point");
    assert_eq!(given, Some((forked.id.clone(), point)));
    assert_eq!(forked.from.workspace.as_ref(), Some(&own));
    let open = store.open(&forked.id).expect("open the fork");
    assert_eq!(open.meta().cwd, "/trees/otter/sub");
    assert_eq!(open.meta().forked_from.as_ref(), Some(&forked.from));
    let moves = |id: &SessionId| {
        let events = store.committed(id).expect("a log");
        let moves = events.into_iter().filter_map(|event| match event.payload {
            EventPayload::SessionMoved { fork, .. } => Some(fork),
            _ => None,
        });
        moves.collect::<Vec<_>>()
    };
    assert_eq!(moves(&forked.id), [Some(own)]);

    let here = store
        .fork_placed::<StoreError>(&id, None, |_, point| {
            Ok(Some(ForkPlace {
                cwd: point.cwd.clone(),
                workspace: ForkWorkspace::here(point.cwd.as_str()),
            }))
        })
        .expect("a fork");
    assert_eq!(here.from.workspace, Some(ForkWorkspace::here("/work")));
    assert!(moves(&here.id).is_empty());
}

/// The point says which turns come along and whether the session went on after them, also
/// with a turn that is not finished.
#[test]
fn a_fork_point_says_what_the_session_did_since() {
    let (_home, store) = store();
    let (id, dir) = forkable(&store);
    let (first, second) = (TurnId::from("turn_2"), TurnId::new("turn_4"));
    let point = |turn, turns: &[&TurnId], went_on| ForkPoint {
        cwd: "/work".to_owned(),
        turn,
        turns: turns.iter().copied().cloned().collect(),
        went_on,
    };
    let early = store.fork_point(&id, Some(1)).expect("a point");
    assert_eq!(early, point(1, &[&first], true));
    let latest = store.fork_point(&id, None).expect("a point");
    assert_eq!(latest, point(2, &[&first, &second], false));

    let running = Event::committed(
        11,
        "2026-12-18T10:01:00.000Z".to_owned(),
        CommittedPayload::TurnStarted {
            turn_id: TurnId::from("turn_10"),
        },
    );
    append(&dir, &jsonl(&[running]));
    let latest = store.fork_point(&id, None).expect("a point");
    assert_eq!(latest, point(2, &[&first, &second], true));
    assert!(store.fork_point(&id, Some(3)).is_err());
}

/// Nothing of the session stays when there is no place for it, and no place is asked for
/// when the source cannot be forked.
#[test]
fn a_fork_with_no_place_is_not_made() {
    let (home, store) = store();
    let (id, _dir) = forkable(&store);
    let count = || {
        fs::read_dir(home.path().join("sessions"))
            .expect("sessions")
            .count()
    };
    let before = count();
    store
        .fork_placed::<StoreError>(&id, None, |_, _| Err(StoreError::NotFound(id.clone())))
        .expect_err("no place");
    assert_eq!(count(), before);
    store
        .fork_placed::<StoreError>(&id, Some(99), |_, _| panic!("asked for a place"))
        .expect_err("no such turn");
}

/// The message is the session's wherever it is. A fork from before the move takes the
/// folder and leaves the message.
#[test]
fn a_waiting_message_moves_with_its_session_and_not_with_a_fork() {
    let (_home, store) = store();
    let (id, _dir) = with_a_queue(&store);
    let waiting = |id: &SessionId| {
        let left = crate::queue::Left::by(&store.committed(id).expect("its log"));
        let ids = left.messages.into_iter().map(|message| message.id);
        ids.collect::<Vec<_>>()
    };
    let before = waiting(&id);
    assert_eq!(before, [servo_agent_plugin_sdk::QueueId::new("queue_2")]);
    let open = store.open(&id).expect("open");
    store.record_move(open, "/elsewhere").expect("moved");
    assert_eq!(waiting(&id), before);

    let forked = store.fork(&id, Some(1)).expect("a fork before the move");
    assert_eq!(waiting(&forked.id), []);
    let fork = store.open(&forked.id).expect("its log has no gap");
    assert_eq!(fork.meta().cwd, "/elsewhere");
}

#[test]
fn a_saved_output_is_opened_only_from_the_sessions_own_folder() {
    let (home, store) = store();
    let open = store.create(new_session("/work")).expect("it is made");
    let outputs = open.outputs_dir();
    std::fs::create_dir_all(&outputs).expect("a folder");
    std::fs::write(outputs.join("bash-1.txt"), "all of it").expect("written");
    std::fs::write(home.path().join("bash-2.txt"), "a secret").expect("written");
    let read = |path: &Path| {
        let mut text = String::new();
        let file = open.open_output(&path.display().to_string());
        file.map(|mut file| file.read_to_string(&mut text).map(|_| text))
    };
    let saved = read(&outputs.join("bash-1.txt")).expect("it was saved");
    assert_eq!(saved.expect("text"), "all of it");
    read(&home.path().join("bash-2.txt")).expect_err("it is somewhere else");
    read(&outputs.join("..")).expect_err("no file");
    #[cfg(unix)]
    {
        let link = outputs.join("bash-3.txt");
        std::os::unix::fs::symlink(home.path().join("bash-2.txt"), &link).expect("a link");
        read(&link).expect_err("it leads elsewhere");
    }
}

/// Events are read straight from their line. The way through a JSON value reads what
/// older versions wrote too, and the two must agree on every record of every version.
#[test]
fn a_line_read_directly_is_the_event_read_through_a_value() {
    let logs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/logs");
    let mut lines = 0;
    for log in fs::read_dir(logs).expect("the logs of earlier versions") {
        let text = fs::read_to_string(log.expect("a log").path()).expect("a log");
        for line in text.lines() {
            let direct = servo_agent_plugin_sdk::protocol::Logged::parse_line(line.as_bytes());
            let value: Event = serde_json::from_str(line).expect("an event");
            assert_eq!(direct.expect("an event").into_event(), value);
            lines += 1;
        }
    }
    assert!(lines > 100, "{lines}");
}

/// Lines are parsed on several threads once there are many, and nothing of it shows.
#[test]
fn a_long_log_is_read_in_order_up_to_its_first_wrong_line() {
    let line = |seq: usize, text: &str| {
        let said = CommittedPayload::SteerRefused {
            turn_id: text.to_owned().into(),
        };
        let event = Event::committed(seq as u64, "2026-12-28T10:00:00.000Z", said);
        serde_json::to_string(&event).expect("an event") + "\n"
    };
    let long = "x".repeat(20_000);
    let mut log: Vec<String> = (1..=900).map(|seq| line(seq, &long)).collect();
    log.push(line(901, "short"));
    let read = parse_log(Path::new("log"), log.concat().as_bytes(), true).expect("a log");
    let seqs: Vec<_> = read.events.iter().filter_map(Event::seq).collect();
    assert_eq!(seqs, (1..=901).collect::<Vec<_>>());
    assert_eq!(read.good, log.concat().len() as u64);
    assert_eq!(read.lines.len(), 901);

    // The first is named, whichever thread is done first.
    log[700] = "{}\n".to_owned();
    log[650] = line(3, "again");
    let wrong = parse_log(Path::new("log"), log.concat().as_bytes(), false);
    let wrong = wrong.err().expect("a corrupt log").to_string();
    assert!(wrong.contains("line 651: seq 3 follows 650"), "{wrong}");
}

/// What an agent spends is part of what the session above it may, so its copy of that
/// session's log says nothing of a budget.
#[test]
fn a_persons_fork_has_the_budget_its_source_had_last() {
    let (_home, store) = store();
    let (source, dir) = forkable(&store);
    let last = store.committed(&source).expect("the log").len() as u64;
    let budget = |offset: u64, cost_micros| {
        let payload = CommittedPayload::BudgetChanged { cost_micros };
        Event::committed(last + offset, "2026-12-09T10:00:09.000Z", payload)
    };
    append(&dir, &jsonl(&[budget(1, Some(9)), budget(2, Some(4))]));

    let once = store.fork(&source, Some(1)).expect("a fork");
    let twice = store.fork(&once.id, None).expect("a fork of it");
    for forked in [once.id, twice.id] {
        let events = store.committed(&forked).expect("its log");
        assert_eq!(crate::spending::chosen(&events), Some(Some(4)));
    }
}
