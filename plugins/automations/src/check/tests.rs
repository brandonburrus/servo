use std::fs::{self, File};
use std::process::Command;
use std::time::{Duration, SystemTime};

use serde_json::{Map, json};
use servo_agent_sdk::{RunState, RunStatus, SeenSession, SessionId};

use super::{Check, Source};
use crate::desk::tests::{Office, clock, done};

const GIT: &str = "git: { branch: main }";
const FILES: &str = "files: { paths: [\"docs/**\", \"*.md\"] }";
const SESSION: &str = "session: { ends: true }";

/// Run `git` in the folder of `news`, at `at` by its clock.
fn git(office: &Office, at: &str, args: &[&str]) {
    let at = clock(at).timestamp().to_string();
    let done = Command::new("git")
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(office.host.home.join("news"))
        .env("GIT_AUTHOR_NAME", "Ada")
        .env("GIT_COMMITTER_NAME", "Ada")
        .env("GIT_AUTHOR_DATE", &at)
        .env("GIT_COMMITTER_DATE", &at)
        .output()
        .expect("git");
    assert!(done.status.success(), "{done:?}");
}

/// The title of a run for the last commit alone.
fn new_commit(office: &Office) -> String {
    let id = std::process::Command::new("git")
        .args(["log", "-1", "--format=New commit on main: %h", "main"])
        .current_dir(office.host.home.join("news"))
        .output()
        .expect("git runs");
    String::from_utf8(id.stdout)
        .expect("text")
        .trim()
        .to_owned()
}

fn commit(office: &Office, at: &str, subject: &str) {
    git(office, at, &["commit", "--allow-empty", "-qm", subject]);
}

/// Write `name` in the folder of `news`, as changed at `at`.
fn write(office: &Office, at: &str, name: &str, text: &str) {
    let path = office.host.home.join("news").join(name);
    fs::create_dir_all(path.parent().expect("a folder")).expect("made");
    fs::write(&path, text).expect("written");
    let file = File::options().write(true).open(&path).expect("a file");
    file.set_modified(system(at)).expect("a time");
}

fn system(at: &str) -> SystemTime {
    clock(at).timestamp().try_into().expect("a time")
}

/// The title and text of what the last run is for.
fn item(office: &Office) -> (String, String) {
    let started = office.host.started.lock().expect("started");
    let run = started.last().expect("a run");
    let item = run.item.clone().expect("an item");
    assert_eq!(run.automation.item.as_deref(), Some(item.id.as_str()));
    (item.title, item.text.unwrap_or_default())
}

#[test]
fn a_check_is_read_from_its_key() {
    let read = |kind: &str, value, every: Option<&str>| {
        let every = every.map(|every| ("every".to_owned(), every.into()));
        Check::read(kind, value, every.into_iter().collect(), None).expect("a check")
    };
    let check = read("git", json!({ "branch": "feat/x" }), Some("15m")).expect("a check");
    assert_eq!(check.every, Duration::from_secs(900));
    let branch = "feat/x".to_owned();
    assert_eq!(check.source, Source::Git { branch });
    let check = read("session", json!({ "ends": true }), None).expect("a check");
    assert_eq!(check.every, Duration::from_secs(300));
    assert_eq!(
        check.words(),
        "When a session of yours in the folder ends. Looks every 5 minutes"
    );
    let bad = [
        ("git", json!("main"), None, "it needs branch"),
        ("git", json!({ "branch": "--all" }), None, "names no branch"),
        ("git", json!({ "branch": "a..b" }), None, "names no branch"),
        (
            "git",
            json!({ "branch": "a", "tag": 1 }),
            None,
            "tag is not",
        ),
        ("files", json!({ "paths": [] }), None, "paths is empty"),
        ("files", json!({ "paths": ["../x"] }), None, "not a path"),
        ("files", json!({ "paths": ["/etc/*"] }), None, "not a path"),
        ("files", json!({ "paths": ["a[" ] }), None, "a["),
        ("files", json!({ "paths": "docs" }), None, "must be a list"),
        ("session", json!({ "ends": false }), None, "must be true"),
        (
            "session",
            json!({ "ends": true }),
            Some("30s"),
            "from 1m to 1d",
        ),
        (
            "session",
            json!({ "ends": true }),
            Some("2d"),
            "from 1m to 1d",
        ),
        (
            "session",
            json!({ "ends": true }),
            Some("soon"),
            "not a time",
        ),
    ];
    for (kind, value, every, why) in bad {
        let said = read(kind, value.clone(), every).expect_err("refused");
        assert!(said.contains(why), "{kind} {value}: {said}");
    }
    assert!(Check::read("cron", json!("x"), Map::new(), None).is_none());
}

#[tokio::test]
async fn new_commits_on_a_branch_start_one_run() {
    let office = Office::new();
    git(&office, "28 07:00", &["init", "-q"]);
    commit(&office, "28 07:00", "First");
    office.turn_on(GIT, "", "28 08:00");
    assert_eq!(office.tick("28 08:00").await.as_deref(), Some("28 08:05"));
    commit(&office, "28 08:01", "Second");
    office.tick("28 08:04").await;
    assert_eq!(office.host.count(), 0);

    commit(&office, "28 08:04", "Third");
    git(&office, "28 08:04", &["checkout", "-qb", "other"]);
    commit(&office, "28 08:04", "Elsewhere");
    office.tick("28 08:05").await;
    assert_eq!(office.host.count(), 1);
    let (title, text) = item(&office);
    assert_eq!(title, "2 new commits on main");
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    // Anyone may have written what a commit says of itself.
    for words in ["Ada", "Second", "Third"] {
        assert!(!text.contains(words), "{text}");
    }

    office.host.is(1, done("Fine.", 0));
    office.tick("28 08:10").await;
    office.tick("28 08:15").await;
    assert_eq!(office.host.count(), 1);
    let log = office.desk.store.read_log("news").expect("a log");
    let logged = log[0].item.as_ref().expect("an item");
    assert_eq!(
        (logged.title.as_str(), &logged.text),
        ("2 new commits on main", &None)
    );
}

#[tokio::test]
async fn what_a_run_did_starts_no_other_and_what_the_owner_did_meanwhile_does() {
    let office = Office::new();
    git(&office, "28 07:00", &["init", "-q"]);
    commit(&office, "28 07:00", "First");
    office.turn_on(GIT, "", "28 08:00");
    office.tick("28 08:00").await;
    commit(&office, "28 08:01", "Second");
    office.tick("28 08:05").await;
    assert_eq!(item(&office).0, new_commit(&office));

    // Its own commit is passed over. One made while it waits for the owner is not.
    commit(&office, "28 08:07", "By the run");
    office.host.is(1, RunStatus::new(RunState::NeedsYou));
    office.tick("28 08:08").await;
    commit(&office, "28 08:12", "By the owner");
    let by_the_owner = new_commit(&office);
    office.host.is(1, RunStatus::new(RunState::Working));
    office.tick("28 08:14").await;
    commit(&office, "28 08:15", "By the run again");
    office.host.is(1, done("", 0));
    office.tick("28 08:16").await;
    office.tick("28 08:21").await;
    assert_eq!(office.host.count(), 2);
    let (title, _) = item(&office);
    assert_eq!(title, by_the_owner);
    let log = office.log().join("\n");
    assert!(
        log.contains("ignored: 1 commit on main came while an automation worked there"),
        "{log}"
    );
}

#[tokio::test]
async fn a_branch_that_was_rewritten_or_is_gone_is_said_so() {
    let office = Office::new();
    office.turn_on(GIT, "", "28 08:00");
    office.tick("28 08:00").await;
    office.tick("28 08:05").await;
    let told = office.host.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("is no repository with a branch main"),
        "{told:?}"
    );

    git(&office, "28 08:06", &["init", "-q"]);
    commit(&office, "28 08:06", "First");
    commit(&office, "28 08:07", "Second");
    office.tick("28 08:10").await;
    git(
        &office,
        "28 08:11",
        &[
            "commit",
            "--amend",
            "--allow-empty",
            "-qm",
            "Second, better",
        ],
    );
    office.tick("28 08:15").await;
    assert_eq!(office.host.count(), 1);
    assert_eq!(item(&office).0, new_commit(&office));

    // One that went back has nothing new.
    office.host.is(1, done("", 0));
    office.tick("28 08:16").await;
    git(&office, "28 08:18", &["reset", "-q", "--hard", "HEAD~1"]);
    office.tick("28 08:20").await;
    assert_eq!(office.host.count(), 1);
}

#[tokio::test]
async fn files_start_a_run_once_they_are_still() {
    let office = Office::new();
    write(&office, "28 07:00", "docs/a/one.txt", "1");
    write(&office, "28 07:00", "docs/two.txt", "2");
    office.turn_on(FILES, "", "28 08:00");
    office.tick("28 08:00").await;

    write(&office, "28 08:03", "docs/a/one.txt", "changed");
    write(&office, "28 08:03", "README.md", "new");
    write(&office, "28 08:05", "docs/three.txt", "new");
    write(&office, "28 08:05", "src/main.rs", "not one of them");
    write(&office, "28 08:05", "src/notes.md", "nor this");
    office.tick("28 08:05").await;
    assert_eq!(office.host.count(), 0);
    office.tick("28 08:06").await;
    let (title, text) = item(&office);
    assert_eq!(title, "3 files changed");
    assert_eq!(
        text,
        "README.md (new)\ndocs/a/one.txt (changed)\ndocs/three.txt (new)"
    );

    // What the run writes is its own.
    write(&office, "28 08:08", "docs/two.txt", "by the run");
    office.host.is(1, done("", 0));
    office.tick("28 08:09").await;
    office.tick("28 08:11").await;
    assert_eq!(office.host.count(), 1);
    let log = office.log().join("\n");
    assert!(
        log.contains("ignored: 1 file changed while an automation"),
        "{log}"
    );

    fs::remove_file(office.host.home.join("news/README.md")).expect("removed");
    let folder = File::open(office.host.home.join("news")).expect("the folder");
    folder.set_modified(system("28 08:13")).expect("a time");
    office.tick("28 08:16").await;
    assert_eq!(item(&office).0, "README.md was deleted");
}

#[tokio::test]
async fn a_run_in_a_worktree_leaves_the_files_of_the_folder_to_the_owner() {
    let office = Office::new();
    office.turn_on(FILES, "worktree: true\n", "28 08:00");
    office.tick("28 08:00").await;
    write(&office, "28 08:01", "docs/one.txt", "1");
    office.tick("28 08:05").await;
    write(&office, "28 08:06", "docs/one.txt", "by the owner");
    office.host.is(1, done("", 0));
    office.tick("28 08:10").await;
    assert_eq!(item(&office).0, "docs/one.txt changed");
    assert_eq!(office.host.count(), 2);
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_out_of_the_folder_is_not_followed() {
    let office = Office::new();
    let outside = tempfile::tempdir().expect("a folder");
    fs::create_dir_all(office.host.home.join("news/docs")).expect("made");
    let link = office.host.home.join("news/docs/link");
    std::os::unix::fs::symlink(outside.path(), link).expect("a link");
    office.turn_on(FILES, "", "28 08:00");
    office.tick("28 08:00").await;
    fs::write(outside.path().join("new.txt"), "new").expect("written");
    office.tick("28 08:05").await;
    assert_eq!(office.host.count(), 0);
}

fn session(id: &str, at: &str) -> SeenSession {
    SeenSession::new(SessionId::from(id), system(at)).with_title(Some(format!("Work {id}")))
}

#[tokio::test]
async fn a_session_that_ends_starts_a_run_and_one_of_an_automation_does_not() {
    let office = Office::new();
    let set = |sessions| *office.host.sessions.lock().expect("sessions") = sessions;
    set(vec![
        session("s1", "28 07:00").with_open(true),
        session("s2", "28 07:00"),
    ]);
    office.turn_on(SESSION, "", "28 08:00");
    office.tick("28 08:00").await;
    // It only pauses, and nothing of it changes.
    office.tick("28 08:05").await;
    assert_eq!(office.host.count(), 0);

    set(vec![
        // Its last line is from before the last look, and it was open then.
        session("s1", "28 08:01"),
        session("s2", "28 07:00"),
        session("s3", "28 08:07").with_automation(true),
        session("s4", "28 08:07").with_open(true),
    ]);
    office.tick("28 08:10").await;
    assert_eq!(office.host.count(), 1);
    let (title, text) = item(&office);
    assert_eq!(
        (title.as_str(), text.as_str()),
        ("A session ended: Work s1", "Session ID: s1")
    );

    office.host.is(1, done("", 0));
    office.tick("28 08:15").await;
    assert_eq!(office.host.count(), 1);
}

#[tokio::test]
async fn at_most_twenty_sessions_are_taken_at_once_and_ten_wait() {
    let office = Office::new();
    office.turn_on(SESSION, "", "28 08:00");
    office.tick("28 08:00").await;
    let ended = (0..21).map(|nth| session(&format!("s{nth:02}"), "28 08:01"));
    *office.host.sessions.lock().expect("sessions") = ended.collect();
    office.tick("28 08:05").await;
    // One works, and nine wait after it, of the twenty.
    assert_eq!(office.entry().line.len(), 9);
    assert_eq!(office.log().len(), 10);
}

#[tokio::test]
async fn what_was_known_counts_for_a_day_after_it_was_turned_off() {
    for (again, runs) in [("29 07:00", 1), ("29 09:00", 0)] {
        let office = Office::new();
        office.turn_on(FILES, "", "28 08:00");
        office.tick("28 08:00").await;
        office.desk.turn_off("news", "", false).await.expect("off");
        write(&office, "28 10:00", "docs/new.txt", "new");
        office.turn_on(FILES, "", again);
        office.tick(again).await;
        assert_eq!(office.host.count(), runs, "{again}");
    }
}

#[tokio::test]
async fn the_service_looks_only_when_a_check_is_due() {
    let office = Office::new();
    office.turn_on("session: { ends: true }\n    every: 1h", "", "28 08:00");
    let wants = |at: &str| office.desk.wants(&clock(at)).expect("an answer");
    assert!(wants("28 08:00"));
    assert_eq!(office.tick("28 08:00").await.as_deref(), Some("28 09:00"));
    assert!(!wants("28 08:59"));
    assert!(wants("28 09:00"));
    // The clock was set back by days.
    assert!(wants("25 09:00"));
    // It has no time and is on all the same.
    assert!(office.entry().on);
}

#[test]
fn the_state_file_can_be_from_before_there_were_checks() {
    let old = r#"{"version":1,"automations":{"a":{"on":true,"line":[{"due":"2026-12-28T08:00:00Z"}]}},
        "day":{"date":null,"spent":{"cost_micros":0,"tokens":0},"runs":0},"told":null}"#;
    let state: crate::state::State = serde_json::from_str(old).expect("read");
    assert!(state.worked.is_empty() && state.automations["a"].check_at.is_none());
}
