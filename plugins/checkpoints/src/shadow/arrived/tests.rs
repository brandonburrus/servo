use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use servo_agent_plugin_sdk::TurnId;

use super::super::{Kind, Since};
use super::*;
use crate::git::testing::{commit, repository, run};
use crate::settings::Settings;

const LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";

/// A checkout with a clone of somebody else's beside it, and the repository both push to.
struct World {
    _temp: tempfile::TempDir,
    base: PathBuf,
    root: PathBuf,
    theirs: PathBuf,
    plugin_dir: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        let theirs = base.join("theirs");
        repository(&theirs, false);
        long_ago(&theirs, "lines", LINES, "lines");
        run(&base, &["clone", "--quiet", "--bare", "theirs", "hub"]);
        run(&theirs, &["remote", "add", "origin", "../hub"]);
        run(&base, &["clone", "--quiet", "hub", "mine"]);
        let plugin_dir = base.join("plugin");
        fs::create_dir_all(&plugin_dir).expect("plugin dir");
        Self {
            root: base.join("mine"),
            theirs,
            plugin_dir,
            base,
            _temp: temp,
        }
    }

    fn open(&self) -> Shadow {
        let settings = Settings::default();
        Shadow::open(&self.plugin_dir, &self.root, Some(&settings))
            .expect("opens")
            .expect("a checkout")
    }

    /// The shadow once the first turn of the session has started.
    fn started(&self) -> Shadow {
        let shadow = self.open();
        shadow
            .turn_started(&TurnId::from("t1"), None)
            .expect("starts");
        shadow
    }

    fn write(&self, name: &str, contents: &str) {
        fs::write(self.root.join(name), contents).expect("write");
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.root.join(name)).expect("read")
    }

    /// Somebody else commits a file and pushes it.
    fn they_push(&self, name: &str, contents: &str) {
        commit(&self.theirs, name, contents, "theirs");
        run(&self.theirs, &["push", "--quiet", "origin", "main"]);
    }

    fn git(&self, args: &[&str]) {
        run(&self.root, args);
    }
}

/// A commit from before the session, by its dates.
fn long_ago(dir: &Path, name: &str, contents: &str, message: &str) {
    fs::write(dir.join(name), contents).expect("write");
    run(dir, &["add", name]);
    let when = "2020-01-01T00:00:00Z";
    let done = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Servo Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(["commit", "--quiet", "-m", message])
        .env("GIT_AUTHOR_DATE", when)
        .env("GIT_COMMITTER_DATE", when)
        .status();
    assert!(done.expect("git runs").success());
}

/// The files that differ in `since`, each with the lines that it gained and lost.
fn changed_in(shadow: &Shadow, since: Since) -> Vec<(String, u64, u64)> {
    let files = shadow
        .compare(since)
        .expect("compares")
        .expect("a start")
        .files;
    let of = |file: servo_agent_plugin_sdk::ChangedFile| {
        let counts = file.counts.unwrap_or_default();
        (file.path, counts.added, counts.removed)
    };
    files.into_iter().map(of).collect()
}

fn changed(shadow: &Shadow) -> Vec<(String, u64, u64)> {
    changed_in(shadow, Since::Session)
}

fn file(name: &str, added: u64, removed: u64) -> (String, u64, u64) {
    (name.to_owned(), added, removed)
}

fn take(shadow: &Shadow, label: &str) -> Option<super::super::Row> {
    shadow
        .snapshot(Kind::Call, label, None, None)
        .expect("snapshots")
}

#[test]
fn a_pull_is_no_change_and_an_edit_beside_it_is() {
    let world = World::new();
    let shadow = world.started();
    world.write("own.txt", "mine\n");
    world.they_push("README", "theirs\n");
    world.they_push("new.txt", "theirs\n");
    world.git(&["pull", "--quiet"]);
    assert_eq!(changed(&shadow), [file("own.txt", 1, 0)]);
    // Also once the refs are in one file.
    world.git(&["pack-refs", "--all"]);
    assert_eq!(changed(&world.open()), [file("own.txt", 1, 0)]);
}

#[test]
fn what_was_not_committed_before_the_session_stays_out_of_it_after_a_pull() {
    let world = World::new();
    world.write("lines", &LINES.replace('1', "before"));
    let shadow = world.started();
    world.they_push("lines", &LINES.replace('9', "theirs"));
    world.git(&["pull", "--quiet", "--rebase", "--autostash"]);
    assert_eq!(changed(&shadow), []);
    world.write("lines", &world.read("lines").replace('5', "own"));
    assert_eq!(changed(&shadow), [file("lines", 1, 1)]);
}

#[test]
fn a_merge_leaves_the_lines_that_the_session_committed() {
    let world = World::new();
    let shadow = world.started();
    commit(&world.root, "lines", &LINES.replace('1', "own"), "own");
    world.they_push("lines", &LINES.replace('9', "theirs"));
    world.they_push("new.txt", "theirs\n");
    world.git(&["pull", "--quiet", "--no-rebase", "--no-edit"]);
    assert_eq!(changed(&shadow), [file("lines", 1, 1)]);
}

#[test]
fn a_rebase_leaves_what_the_session_committed_and_not_what_was_there_before_it() {
    let world = World::new();
    long_ago(&world.root, "old.txt", "not pushed\n", "before the session");
    let shadow = world.started();
    commit(&world.root, "lines", &LINES.replace('1', "own"), "own");
    world.they_push("lines", &LINES.replace('9', "theirs"));
    world.git(&["pull", "--quiet", "--rebase"]);
    assert_eq!(changed(&shadow), [file("lines", 1, 1)]);
}

#[test]
fn a_merge_that_waits_for_its_conflicts_is_no_change_but_the_conflict() {
    let world = World::new();
    let shadow = world.started();
    commit(&world.root, "lines", &LINES.replace('1', "own"), "own");
    world.they_push("lines", &LINES.replace('1', "theirs"));
    world.they_push("new.txt", "theirs\n");
    world.git(&["fetch", "--quiet"]);
    let merge = Command::new("git")
        .arg("-C")
        .arg(&world.root)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
        .args(["merge", "--quiet", "origin/main"])
        .output();
    assert!(!merge.expect("git runs").status.success(), "it conflicts");
    let names = |shadow| changed(shadow).into_iter().map(|(name, ..)| name);
    assert_eq!(names(&shadow).collect::<Vec<_>>(), ["lines"]);
    world.write("lines", &LINES.replace('1', "both"));
    world.git(&["commit", "--quiet", "--all", "--no-edit"]);
    assert_eq!(changed(&shadow), [file("lines", 1, 1)]);
}

#[test]
fn a_branch_switch_is_no_change_and_what_was_committed_on_a_branch_is_back_with_it() {
    let world = World::new();
    world.git(&["switch", "--quiet", "--create", "other"]);
    long_ago(&world.root, "other.txt", "there before\n", "other");
    world.git(&["switch", "--quiet", "main"]);
    let shadow = world.started();
    world.git(&["switch", "--quiet", "other"]);
    assert_eq!(changed(&shadow), []);

    commit(&world.root, "own.txt", "own\n", "own");
    world.git(&["push", "--quiet", "origin", "other"]);
    assert_eq!(
        changed(&shadow),
        [file("own.txt", 1, 0)],
        "pushed is still own"
    );
    world.git(&["switch", "--quiet", "main"]);
    assert_eq!(changed(&shadow), []);
    world.git(&["switch", "--quiet", "other"]);
    assert_eq!(changed(&shadow), [file("own.txt", 1, 0)]);
}

#[test]
fn an_amended_commit_from_before_the_session_counts_only_what_was_added_to_it() {
    let world = World::new();
    long_ago(&world.root, "old.txt", "before\n", "before the session");
    let shadow = world.started();
    world.write("own.txt", "own\n");
    world.git(&["add", "own.txt"]);
    world.git(&["commit", "--quiet", "--amend", "--no-edit"]);
    assert_eq!(changed(&shadow), [file("own.txt", 1, 0)]);
    world.they_push("new.txt", "theirs\n");
    world.git(&["pull", "--quiet", "--no-rebase", "--no-edit"]);
    assert_eq!(changed(&shadow), [file("own.txt", 1, 0)]);
}

#[test]
fn what_an_agent_committed_in_its_own_worktree_counts_once_it_is_merged() {
    let world = World::new();
    let shadow = world.started();
    world.git(&["worktree", "add", "--quiet", "-b", "agent", "../agent"]);
    let agent = world.base.join("agent");
    commit(&agent, "agent.txt", "by an agent\n", "agent");
    world.they_push("new.txt", "theirs\n");
    world.git(&["pull", "--quiet"]);
    world.git(&["merge", "--quiet", "--no-edit", "agent"]);
    world.git(&["worktree", "remove", "../agent"]);
    world.git(&["branch", "--quiet", "--delete", "agent"]);
    assert_eq!(changed(&shadow), [file("agent.txt", 1, 0)]);
}

#[test]
fn a_linked_worktree_follows_its_own_head() {
    let mut world = World::new();
    world.git(&["worktree", "add", "--quiet", "-b", "linked", "../linked"]);
    world.root = world.base.join("linked");
    let shadow = world.started();
    world.write("own.txt", "own\n");
    world.they_push("new.txt", "theirs\n");
    world.git(&["pull", "--quiet", "origin", "main"]);
    assert_eq!(changed(&shadow), [file("own.txt", 1, 0)]);
}

#[test]
fn a_shallow_clone_can_pull() {
    let mut world = World::new();
    let hub = format!("file://{}", world.base.join("hub").display());
    run(
        &world.base,
        &["clone", "--quiet", "--depth=1", &hub, "shallow"],
    );
    world.root = world.base.join("shallow");
    let shadow = world.started();
    world.write("own.txt", "own\n");
    world.they_push("new.txt", "theirs\n");
    world.git(&["pull", "--quiet"]);
    assert_eq!(changed(&shadow), [file("own.txt", 1, 0)]);
}

#[test]
fn a_pulled_file_that_is_ignored_is_not_taken_for_a_deleted_one() {
    let world = World::new();
    let shadow = world.started();
    world.they_push(".gitignore", "*.log\n");
    fs::write(world.theirs.join("kept.log"), "tracked\n").expect("write");
    run(&world.theirs, &["add", "--force", "kept.log"]);
    world.they_push("new.txt", "theirs\n");
    world.git(&["pull", "--quiet"]);
    assert_eq!(changed(&shadow), []);
}

#[test]
fn a_turn_does_not_count_what_was_pulled_in_it_nor_after_it() {
    let world = World::new();
    let shadow = world.started();
    world.write("own.txt", "own\n");
    world.they_push("new.txt", "theirs\n");
    world.git(&["pull", "--quiet"]);
    shadow.turn_ended().expect("ends");
    world.they_push("later.txt", "theirs\n");
    world.git(&["pull", "--quiet"]);
    assert_eq!(changed_in(&shadow, Since::Turn), [file("own.txt", 1, 0)]);
}

#[test]
fn a_session_of_a_servo_that_kept_no_commit_reads_it_from_the_log() {
    let world = World::new();
    let shadow = world.started();
    for name in ["refs/servo/session", "refs/servo/head"] {
        let state = shadow.state(name).expect("reads").expect("a state");
        let bare = shadow.commit(&state.tree, None, "turn t1\n", state.at + 1);
        let update = format!("update {name} {}\n", bare.expect("commits"));
        shadow.update_refs(&update).expect("moves");
    }
    // A log only has whole seconds.
    std::thread::sleep(std::time::Duration::from_millis(2100));
    world.write("own.txt", "own\n");
    world.they_push("new.txt", "theirs\n");
    world.git(&["pull", "--quiet"]);
    let shadow = world.open();
    assert_eq!(changed(&shadow), [file("own.txt", 1, 0)]);
}

#[test]
fn a_pull_is_no_restore_point_and_going_back_keeps_what_it_brought() {
    let world = World::new();
    let shadow = world.started();
    world.write("lines", &LINES.replace('1', "own"));
    let edit = take(&shadow, "edit").expect("a restore point");
    world.they_push("new.txt", "theirs\n");
    world.they_push("lines", &LINES.replace('9', "theirs"));
    world.git(&["pull", "--quiet", "--rebase", "--autostash"]);
    assert_eq!(shadow.now().expect("now").unkept, 0);
    assert_eq!(take(&shadow, "pull"), None);
    assert_eq!(shadow.rows().expect("rows").len(), 1);

    let undone = shadow.undo(&edit).expect("undoes");
    assert_eq!(undone.changed_back, ["lines"]);
    assert!(undone.removed.is_empty() && undone.outside.is_empty());
    assert_eq!(world.read("lines"), LINES.replace('9', "theirs"));
    assert_eq!(world.read("new.txt"), "theirs\n");
    assert_eq!(changed(&shadow), []);
}

#[test]
fn a_command_that_pulls_and_edits_is_a_restore_point_of_the_edit() {
    let world = World::new();
    let shadow = world.started();
    world.they_push("new.txt", "theirs\n");
    world.git(&["pull", "--quiet"]);
    commit(&world.root, "own.txt", "own\n", "own");
    let row = take(&shadow, "pull and commit").expect("a restore point");
    assert_eq!(row.files, 1);
    let causes = shadow.causes(&["own.txt".into(), "new.txt".into()], false);
    let causes = causes.expect("causes");
    assert_eq!(causes[0].as_ref().map(Vec::len), Some(1));
    assert_eq!(causes[1].as_ref().map(Vec::len), Some(0));

    let undone = shadow.undo(&row).expect("undoes");
    assert_eq!(undone.removed, ["own.txt"]);
    assert_eq!(world.read("new.txt"), "theirs\n");
}

/// A reset throws edits away, which no commit has.
#[test]
fn what_a_reset_to_the_remote_threw_away_can_be_brought_back() {
    let world = World::new();
    let shadow = world.started();
    world.write("lines", &LINES.replace('1', "own"));
    take(&shadow, "edit").expect("a restore point");
    world.they_push("new.txt", "theirs\n");
    world.git(&["fetch", "--quiet"]);
    world.git(&["reset", "--quiet", "--hard", "origin/main"]);
    assert_eq!(changed(&shadow), []);
    let reset = take(&shadow, "reset").expect("a restore point");
    assert_eq!(reset.files, 1);
    let undone = shadow.undo(&reset).expect("undoes");
    assert_eq!(undone.changed_back, ["lines"]);
    assert_eq!(world.read("lines"), LINES.replace('1', "own"));
    assert_eq!(world.read("new.txt"), "theirs\n");
}
