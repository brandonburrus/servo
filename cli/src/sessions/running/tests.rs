use std::path::PathBuf;

use servo_agent_core::host::HostFiles;
use servo_agent_plugin_sdk::SessionStatus;

use super::super::tests::meta;
use super::super::{rows, table};
use super::*;

/// What the process of `session` says while it is in `state`.
pub(crate) fn host(session: &str, state: HostState) -> HostRecord {
    HostRecord {
        session: SessionId::from(session),
        pid: std::process::id(),
        protocol: 1,
        version: "0.1.0".to_owned(),
        program: PathBuf::from("/nowhere/servo"),
        socket: PathBuf::from("/nowhere/a.sock"),
        cwd: PathBuf::from("/work"),
        title: None,
        state,
        since: "2026-12-24T16:20:11Z".to_owned(),
        line: None,
        agents: 0,
        surfaces: 0,
        attended: false,
        automation: false,
        no_messages: false,
        waits_for: Vec::new(),
        wants_browser: false,
        news: None,
    }
}

/// Those of `hosts`, in a build whose terminals start them.
fn hosted(hosts: impl IntoIterator<Item = HostRecord>) -> Running {
    Running::of_hosts(hosts, true)
}

fn saved(id: &str, status: SessionStatus) -> SessionMeta {
    let mut saved = meta(id, None, "2026-01-01T00:00:00.000Z");
    saved.status = status;
    saved
}

#[test]
fn a_running_session_says_what_it_does_and_a_saved_one_how_it_was_left() {
    let running = hosted([
        host("a", HostState::Working),
        host("b", HostState::NeedsYou),
        host("c", HostState::Idle),
    ]);
    let listed = [
        // What the log says last is not what goes on: the process does.
        saved("a", SessionStatus::Interrupted),
        saved("b", SessionStatus::Active),
        saved("c", SessionStatus::Error),
        saved("d", SessionStatus::Interrupted),
        saved("e", SessionStatus::Error),
        saved("f", SessionStatus::Idle),
        saved("g", SessionStatus::Active),
    ];
    assert_eq!(
        table(&rows(&listed, &running), false),
        "LAST-ACTIVITY     STATUS       BRANCH  TITLE  ID\n\
         2026-01-01 00:00  working      -              a\n\
         2026-01-01 00:00  needs you    -              b\n\
         2026-01-01 00:00  idle         -              c\n\
         2026-01-01 00:00  interrupted  -              d\n\
         2026-01-01 00:00  error        -              e\n\
         2026-01-01 00:00               -              f\n\
         2026-01-01 00:00               -              g\n"
    );
}

/// Until terminals start those processes, `idle` can only be about a saved session.
#[test]
fn a_build_that_starts_no_processes_lists_saved_sessions_as_it_did() {
    let running = Running::of_hosts([], false);
    let status = |status| running.status(&saved("a", status));
    assert_eq!(status(SessionStatus::Idle), "idle");
    assert_eq!(status(SessionStatus::Active), "active");
    assert_eq!(status(SessionStatus::Interrupted), "interrupted");
    assert_eq!(status(SessionStatus::Error), "error");
}

#[test]
fn a_session_whose_process_is_ending_is_a_saved_one() {
    let running = hosted([host("a", HostState::Ending)]);
    assert!(running.of(&SessionId::from("a")).is_none());
    assert_eq!(running.status(&saved("a", SessionStatus::Idle)), "");
}

#[test]
fn a_json_row_says_what_a_running_session_does() {
    let host = HostRecord {
        line: Some("Run `git push origin main`?".to_owned()),
        agents: 2,
        ..host("a", HostState::NeedsYou)
    };
    let session = saved("a", SessionStatus::Active);
    let metas = [session, saved("b", SessionStatus::Idle)];
    let json = |running: &Running| {
        let rows = rows(&metas, running);
        let line = |at: usize| serde_json::to_string(&rows[at]).expect("json");
        (line(0), line(1))
    };

    let running = hosted([host]);
    let (first, second) = json(&running);
    let bare = serde_json::to_string(&metas[0]).expect("json");
    assert_eq!(
        first,
        format!(
            "{},\"running\":{{\"state\":\"needs_you\",\"since\":\"2026-12-24T16:20:11Z\",\
             \"line\":\"Run `git push origin main`?\",\"agents\":2,\"surfaces\":0}}}}",
            &bare[..bare.len() - 1]
        ),
        "the stored keys as they are, `status` among them, then what runs"
    );
    assert_eq!(
        second,
        serde_json::to_string(&metas[1]).expect("json"),
        "a saved session has no such key"
    );

    // The line can quote a command of another session.
    let (first, _) = json(&running.without_lines());
    assert!(!first.contains("git push"), "{first}");
    assert!(first.contains("\"agents\":2"), "{first}");
}

#[test]
fn what_runs_is_read_from_the_files_of_the_processes() {
    let home = tempfile::tempdir().expect("temp");
    let nothing = Running::read(home.path()).expect("no folder is no process");
    assert!(nothing.of(&SessionId::from("a")).is_none());

    let files = HostFiles::new(home.path());
    let _file = files
        .publish(&host("a", HostState::Working))
        .expect("publish");
    let gone = files.publish(&host("b", HostState::Idle)).expect("publish");
    // As when the process is killed: the file stays, and nobody holds it.
    drop(gone);
    let running = Running::read(home.path()).expect("read");
    assert_eq!(
        running.of(&SessionId::from("a")).map(|host| host.state),
        Some(HostState::Working)
    );
    assert!(running.of(&SessionId::from("b")).is_none());
}

#[test]
fn a_folder_that_others_could_write_is_an_error() {
    use std::os::unix::fs::symlink;

    let home = tempfile::tempdir().expect("temp");
    let elsewhere = tempfile::tempdir().expect("temp");
    std::fs::create_dir(home.path().join("run")).expect("run");
    symlink(elsewhere.path(), home.path().join("run/hosts")).expect("link");
    let refused = Running::read(home.path()).expect_err("a link");
    assert!(refused.to_string().contains("hosts"), "{refused}");
}

#[test]
fn the_others_that_run_are_counted_in_one_line() {
    let shown = SessionId::new("shown");
    let titled = |id: &str, state| HostRecord {
        title: Some("tidy".to_owned()),
        ..host(id, state)
    };
    let own = || titled("shown", HostState::NeedsYou);
    let line = |hosts: Vec<HostRecord>| others(&hosts, &shown);
    assert_eq!(line(vec![]), None);
    // The one that is shown, one that ends, and one that nobody has written in yet.
    let unused = HostRecord {
        title: None,
        ..host("unused", HostState::Idle)
    };
    let ending = titled("ending", HostState::Ending);
    assert_eq!(line(vec![own(), ending, unused.clone()]), None);
    let said = line(vec![own(), titled("a", HostState::Idle), unused]);
    assert_eq!(
        said.as_deref(),
        Some("1 other session is running: /sessions")
    );
    let said = line(vec![
        titled("a", HostState::Working),
        titled("b", HostState::NeedsYou),
    ]);
    assert_eq!(
        said.as_deref(),
        Some("2 other sessions are running, 1 needs you: /sessions")
    );
    let waiting = ["a", "b", "c"].map(|id| titled(id, HostState::NeedsYou));
    assert_eq!(
        line(waiting.into()).as_deref(),
        Some("3 other sessions are running, 3 need you: /sessions")
    );
}
