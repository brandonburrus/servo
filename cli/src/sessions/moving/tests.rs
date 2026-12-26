use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use servo_agent_core::{EVENTS_FILE, SessionStore};

use super::*;

/// One stored session in `cwd`, whose log goes on with `records`.
fn session(store: &SessionStore, id: &str, parent: Option<&str>, cwd: &Path, records: &[Value]) {
    let mut created = json!({"type": "session.created", "schema_version": 6,
        "session_id": id, "depth": u8::from(parent.is_some()), "cwd": cwd,
        "model": "scenario", "provider": "mock", "api": "chat_completions",
        "executor": "none", "servo_version": "0.0.0", "plugins": [],
        "system_prompt_sha256": "abc", "system_prompt_blob": "sha256:abc"});
    if let Some(parent) = parent {
        created["parent_id"] = json!(parent);
    }
    let mut text = String::new();
    for (index, mut record) in std::iter::once(created)
        .chain(records.iter().cloned())
        .enumerate()
    {
        record["seq"] = json!(index + 1);
        record["ts"] = json!("2026-12-18T10:00:00.000Z");
        text.push_str(&format!("{record}\n"));
    }
    let dir = store.root().join(id);
    std::fs::create_dir_all(&dir).expect("a session");
    std::fs::write(dir.join(EVENTS_FILE), text).expect("a log");
}

fn spawned(child: &str) -> Value {
    json!({"type": "child.spawned", "child_id": child, "kind": "child", "spec": {"task": "t"}})
}

fn moved_to(store: &SessionStore, id: &str) -> Vec<(String, String)> {
    store
        .committed(&SessionId::from(id.to_owned()))
        .expect("a log")
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::SessionMoved { from, to, .. } => Some((from, to)),
            _ => None,
        })
        .collect()
}

struct Folders {
    _scratch: tempfile::TempDir,
    store: SessionStore,
    old: PathBuf,
    new: PathBuf,
}

fn folders() -> Folders {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let root = scratch.path().canonicalize().expect("canonical");
    let (old, new) = (root.join("old"), root.join("new"));
    for dir in [
        old.join("sub"),
        old.join("gone-there"),
        new.join("sub"),
        root.join("aside"),
    ] {
        std::fs::create_dir_all(dir).expect("a folder");
    }
    let store = SessionStore::new(root.join("home"));
    std::fs::create_dir_all(store.root()).expect("a store");
    Folders {
        store,
        old,
        new,
        _scratch: scratch,
    }
}

fn pair(from: &Path, to: &Path) -> (String, String) {
    (from.display().to_string(), to.display().to_string())
}

#[test]
fn a_session_moves_with_the_agents_that_work_in_its_folder() {
    let f = folders();
    let aside = f.old.parent().expect("a parent").join("aside");
    let below = [spawned("01BELOW"), spawned("01ASIDE"), spawned("01LEFT")];
    session(&f.store, "01TOP", None, &f.old, &below);
    session(&f.store, "01BELOW", Some("01TOP"), &f.old.join("sub"), &[]);
    session(&f.store, "01ASIDE", Some("01TOP"), &aside, &[]);
    session(
        &f.store,
        "01LEFT",
        Some("01TOP"),
        &f.old.join("gone-there"),
        &[],
    );

    let said = move_session(&f.store, "01TOP", &f.new).expect("moved");

    assert_eq!(moved_to(&f.store, "01TOP"), [pair(&f.old, &f.new)]);
    assert_eq!(
        moved_to(&f.store, "01BELOW"),
        [pair(&f.old.join("sub"), &f.new.join("sub"))]
    );
    assert_eq!(moved_to(&f.store, "01ASIDE"), []);
    assert_eq!(moved_to(&f.store, "01LEFT"), []);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].starts_with("Moved 01TOP from "), "{said:?}");
    assert!(said[1].contains("01LEFT stays in"), "{said:?}");

    let again = move_session(&f.store, "01TOP", &f.new).expect("said");
    assert!(again[0].contains("already in"), "{again:?}");
    assert_eq!(moved_to(&f.store, "01TOP").len(), 1);
}

#[test]
fn a_move_cut_short_is_finished_without_moving_an_agent_twice() {
    let f = folders();
    // The new folder is inside the old one, where a moved agent looks like one to move.
    let inner = f.old.join("sub");
    std::fs::create_dir_all(inner.join("sub")).expect("a folder");
    let already = json!({"type": "session.moved", "from": f.old, "to": inner});
    session(&f.store, "01TOP", None, &f.old, &[spawned("01AGENT")]);
    session(&f.store, "01AGENT", Some("01TOP"), &f.old, &[already]);

    move_session(&f.store, "01TOP", &inner).expect("finished");

    assert_eq!(moved_to(&f.store, "01AGENT"), [pair(&f.old, &inner)]);
    assert_eq!(moved_to(&f.store, "01TOP"), [pair(&f.old, &inner)]);
}

#[test]
fn a_move_that_cannot_be_is_refused_with_nothing_written() {
    let f = folders();
    session(&f.store, "01TOP", None, &f.old, &[spawned("01AGENT")]);
    session(&f.store, "01AGENT", Some("01TOP"), &f.old, &[]);
    let refused = |id: &str, dir: &Path| {
        move_session(&f.store, id, dir)
            .expect_err("refused")
            .message()
    };

    let why = refused("01AGENT", &f.new);
    assert!(why.contains("is an agent of session 01TOP"), "{why}");
    let why = refused("01TOP", &f.new.join("nowhere"));
    assert!(why.contains("does not exist"), "{why}");
    std::fs::write(f.new.join("file"), "").expect("a file");
    let why = refused("01TOP", &f.new.join("file"));
    assert!(why.contains("is not a folder"), "{why}");
    refused("01NOTHING", &f.new);

    let held = f
        .store
        .lock_only(&SessionId::from("01AGENT".to_owned()))
        .expect("the agent's lock");
    refused("01TOP", &f.new);
    drop(held);
    assert_eq!(moved_to(&f.store, "01TOP"), []);
    assert_eq!(moved_to(&f.store, "01AGENT"), []);
}

#[test]
fn an_undo_history_is_named_for_the_folder_being_left() {
    let f = folders();
    std::fs::create_dir(f.old.join(".git")).expect("a checkout");
    session(&f.store, "01TOP", None, &f.old, &[]);
    let history = f
        .store
        .root()
        .join("01TOP")
        .join(PLUGIN_STATE_DIR)
        .join(servo_agent_plugin_checkpoints::ID);
    std::fs::create_dir_all(history.join("repo")).expect("a history");

    move_session(&f.store, "01TOP", &f.new).expect("moved");

    assert_eq!(
        std::fs::read_to_string(history.join("checkout")).expect("named"),
        f.old.display().to_string()
    );
}
